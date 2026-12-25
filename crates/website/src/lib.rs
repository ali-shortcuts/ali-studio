//! Website providers section (MaxRouter role), native Rust.
//! Browser driving is in-process CDP (Chrome DevTools Protocol) over a
//! hand-written WebSocket client — no JS runtime, no shelling out.
//! Sites without a reviewed selector map fail closed, exactly like
//! MaxRouter. Reviewed maps for the mapped guest sites (duckai,
//! gemma) are transferred verbatim from MaxRouter in [`maps`];
//! deepseek is login-gated/structural there and fails closed here.
pub mod accounts;
pub mod browser_use;
pub mod cdp_wire;
pub mod companion_auth;
pub mod companion_server;
pub mod config;
pub mod depth;
pub mod drivers;
pub mod identity;
pub mod maps;
pub mod model_display;
pub mod one_browser;
pub mod ops;
pub mod options;
pub mod snapshot;
pub mod traceability;

use drivers::{
    AgentLoopAction, AgentSiteStop, AgentToolDef, AgentToolLoop, CompletionTracker, Observation,
    TurnPhase,
};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
pub struct Site {
    pub id: &'static str,
    pub url: &'static str,
    /// true only where MaxRouter has a reviewed map (duckai, gemma, deepseek)
    pub mapped: bool,
    pub note: &'static str,
}

/// Site registry. URLs are MaxRouter's `sites.mjs` definitions
/// verbatim (the source of truth) — identical to
/// [`drivers::DriverDescriptor::documented_url`] for every site.
/// Earlier values for gemma (`gemma.ai`), g4f (`g4f.chat`) and
/// infinall (`infinall.ai`) were wrong hosts and are corrected here.
pub fn sites() -> Vec<Site> {
    vec![
        Site { id: "duckai", url: "https://duck.ai/", mapped: true, note: "guest, reviewed map transferred from MaxRouter" },
        Site { id: "gemma", url: "https://gemmaai.online/chat", mapped: true, note: "guest, reviewed map transferred from MaxRouter" },
        Site { id: "deepseek", url: "https://chat.deepseek.com/", mapped: true, note: "login-gated, structural driver in MaxRouter; guest chat fails closed" },
        Site { id: "g4f", url: "https://g4f.dev/chat/", mapped: false, note: "BROWSER_MAPPING_REQUIRED" },
        Site { id: "askai", url: "https://askai.free/", mapped: false, note: "BROWSER_MAPPING_REQUIRED" },
        Site { id: "t3-chat", url: "https://t3.chat/", mapped: false, note: "BROWSER_MAPPING_REQUIRED" },
        Site { id: "infinall", url: "https://app.infinall.ai/", mapped: false, note: "BROWSER_MAPPING_REQUIRED" },
        Site { id: "arena", url: "https://arena.ai/", mapped: false, note: "candidate driver only, fail-closed" },
    ]
}

/// Selector map for one site (reviewed, never guessed). Field names
/// mirror MaxRouter's selector keys.
#[derive(Debug, Clone, Default, serde::Deserialize, Serialize)]
pub struct SelectorMap {
    pub composer: String,
    pub send: String,
    pub assistant: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_chat: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_options: Option<String>,
}

/// Minimal WebSocket client (RFC 6455, client-masked text frames).
/// CDP events received while waiting for a command response are
/// buffered in `events` so callers can inspect e.g. Network replies.
pub struct WsClient {
    stream: TcpStream,
    next_id: u64,
    decoder: cdp_wire::WsFrameDecoder,
    pub events: Vec<serde_json::Value>,
}

/// Validate a CDP websocket URL before connecting (wave 11): the
/// one browser is local, so only a loopback `ws://` endpoint with
/// no userinfo and no header-injection characters is ever dialled.
/// A poisoned tab list must not redirect prompts to a remote
/// endpoint or smuggle extra handshake headers.
pub fn validate_cdp_ws_url(ws_url: &str) -> Result<(), String> {
    let rest = ws_url
        .strip_prefix("ws://")
        .ok_or("only ws:// CDP endpoints supported")?;
    if ws_url.len() > 2048
        || ws_url.chars().any(|c| c.is_control() || c.is_whitespace())
        || ws_url.contains(['#', '\\'])
    {
        return Err("CDP websocket URL is malformed".into());
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.contains('@') {
        return Err("CDP websocket URL must not carry userinfo".into());
    }
    // Strict authority shape (wave 15): `[::1]extra` and a bare
    // unbracketed `::1` previously slipped past the port check;
    // only `host`, `host:port`, `[ipv6]` or `[ipv6]:port` dial.
    let (host, port): (&str, Option<&str>) = if let Some(bracketed) = authority.strip_prefix('[')
    {
        let Some((host, tail)) = bracketed.split_once(']') else {
            return Err("CDP websocket URL is malformed".into());
        };
        match tail {
            "" => (host, None),
            _ => match tail.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None => return Err("CDP websocket URL is malformed".into()),
            },
        }
    } else if authority.matches(':').count() > 1 {
        return Err("CDP websocket URL is malformed".into());
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if let Some(port) = port {
        let valid = !port.is_empty()
            && port.bytes().all(|b| b.is_ascii_digit())
            && port.parse::<u32>().is_ok_and(|p| (1..=65535).contains(&p));
        if !valid {
            return Err("CDP websocket URL has a bad port".into());
        }
    }
    if matches!(host.to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "::1") {
        Ok(())
    } else {
        Err(format!(
            "CDP websocket endpoint {host:?} is not loopback; refusing to dial it"
        ))
    }
}

impl WsClient {
    pub fn connect(ws_url: &str) -> Result<Self, String> {
        validate_cdp_ws_url(ws_url)?;
        let rest = ws_url.strip_prefix("ws://").expect("validated above");
        let (hostport, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        // A query/fragment in the target path is not a CDP page
        // endpoint shape; refuse rather than smuggle it into the
        // request line (wave 16).
        if path.contains(['?', '#']) {
            return Err("CDP websocket URL path is malformed".into());
        }
        let mut stream = TcpStream::connect(hostport).map_err(|e| format!("cdp connect: {e}"))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        // Fresh random handshake key per connection (wave 16):
        // the accept value is verified against it, so a local
        // service that is not the browser websocket is refused.
        let key = cdp_wire::base64_encode(&cdp_wire::entropy_bytes(16));
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        let mut byte = [0u8; 1];
        while !buf.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).map_err(|e| format!("cdp handshake: {e}"))?;
            buf.push(byte[0]);
            if buf.len() > 16384 { return Err("cdp handshake too large".into()); }
        }
        let head = String::from_utf8(buf)
            .map_err(|_| "cdp handshake head is not UTF-8".to_string())?;
        cdp_wire::validate_handshake(&head, &key)?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        Ok(Self {
            stream,
            next_id: 1,
            decoder: cdp_wire::WsFrameDecoder::new(),
            events: Vec::new(),
        })
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        // Fresh unpredictable mask per frame (RFC 6455, wave 16).
        let mask_bytes = cdp_wire::entropy_bytes(4);
        let mask = [mask_bytes[0], mask_bytes[1], mask_bytes[2], mask_bytes[3]];
        let frame = cdp_wire::encode_client_frame(opcode, payload, mask);
        self.stream.write_all(&frame).map_err(|e| e.to_string())
    }

    fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(1, text.as_bytes())
    }

    fn recv_text(&mut self) -> Result<String, String> {
        loop {
            match self.decoder.next_event(&mut self.stream)? {
                cdp_wire::WsEvent::Text(text) => return Ok(text),
                cdp_wire::WsEvent::Ping(payload) => {
                    // Answer ping with a pong echoing the payload
                    // (RFC 6455); ignoring it lets a long reply
                    // poll be dropped as unresponsive.
                    let _ = self.send_frame(10, &payload);
                }
                cdp_wire::WsEvent::Pong => {}
                cdp_wire::WsEvent::Close => {
                    return Err("cdp websocket closed by browser".into());
                }
            }
        }
    }

    /// Send one CDP command and wait for its response (buffering
    /// events). Bounded overall (wave 16): the per-read socket
    /// timeout alone let a drip-feeding endpoint reset the clock
    /// forever, wedging the turn with an unknown outcome. An
    /// event flood without our response is likewise refused.
    pub fn call(&mut self, method: &str, params: serde_json::Value) -> Result<serde_json::Value, String> {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or("cdp command id exhausted")?;
        let msg = serde_json::json!({"id": id, "method": method, "params": params});
        self.send_text(&msg.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut events_seen = 0usize;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "cdp call {method} timed out waiting for its response"
                ));
            }
            let _ = self.stream.set_read_timeout(Some(remaining.min(Duration::from_secs(30))));
            let text = self.recv_text()?;
            let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            if v["id"].as_u64() == Some(id) {
                if let Some(err) = v.get("error") {
                    return Err(format!("cdp error: {err}"));
                }
                return Ok(v["result"].clone());
            }
            events_seen += 1;
            if events_seen > 8192 {
                return Err(format!(
                    "cdp call {method} flooded with events and no response"
                ));
            }
            // A late/duplicate response for another command is
            // not an event: never buffer it as network evidence.
            if v.get("method").and_then(|m| m.as_str()).is_none() {
                continue;
            }
            // CDP event: keep for network/evidence inspection
            // (bounded). When full, evict the oldest non-Network
            // event first so a late site refusal (HTTP 418) is
            // never crowded out by page chatter (wave 11).
            if self.events.len() >= 4096 {
                let evict = self
                    .events
                    .iter()
                    .position(|e| {
                        !e["method"].as_str().unwrap_or("").starts_with("Network.")
                    })
                    .unwrap_or(0);
                self.events.remove(evict);
            }
            self.events.push(v);
        }
    }

    fn eval(&mut self, expression: &str) -> Result<serde_json::Value, String> {
        let r = self.call(
            "Runtime.evaluate",
            serde_json::json!({"expression": expression, "returnByValue": true}),
        )?;
        if let Some(exc) = r.get("exceptionDetails") {
            let msg = exc["exception"]["description"]
                .as_str()
                .or_else(|| exc["text"].as_str())
                .unwrap_or("unknown page exception");
            return Err(format!("page evaluate failed: {msg}"));
        }
        Ok(r["result"]["value"].clone())
    }
}

/// HTTP/1.1 GET against the loopback CDP endpoint, framed by
/// the strict shared parser in [`cdp_wire`] (wave 16).
/// Chromium keeps the socket open after the body, so completion
/// is judged by Content-Length / chunked framing, never EOF.
fn http_get_framed(hostport: &str, path: &str) -> Result<(u16, String), String> {
    let mut stream = TcpStream::connect(hostport).map_err(|e| format!("connect {hostport}: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {hostport}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    cdp_wire::read_http_response(&mut stream)
}

/// Discover a running Chromium's page target via its HTTP
/// debugging endpoint. Read-only; the tab list is judged by the
/// same bounded parser as tab planning (wave 16) and the
/// websocket URL must be loopback before it is handed out.
/// Callers that drive a site must still plan the site's one tab
/// (see [`website_chat_evidence`]); this legacy helper only
/// names the first page target.
pub fn discover_page_ws(debug_port: u16) -> Result<String, String> {
    let hostport = format!("127.0.0.1:{debug_port}");
    let (status, payload) = http_get_framed(&hostport, "/json/list")
        .map_err(|e| format!("BROWSER_UNAVAILABLE: no Chromium debugging endpoint on {debug_port} ({e})"))?;
    if status != 200 {
        return Err(format!("BROWSER_UNAVAILABLE: /json/list HTTP {status}"));
    }
    let tabs = one_browser::parse_tab_list(&payload)?;
    let ws = tabs
        .iter()
        .find(|t| t.is_page())
        .and_then(|t| t.web_socket_debugger_url.clone())
        .ok_or_else(|| "BROWSER_UNAVAILABLE: no page target".to_string())?;
    validate_cdp_ws_url(&ws)?;
    Ok(ws)
}

// ---------------------------------------------------------------------
// Guest chat round-trip through the native CDP client
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct ChatOptions {
    pub debug_port: u16,
    /// When set, a PNG screenshot + JSON evidence file are written
    /// here on both success and failure (best effort).
    pub evidence_dir: Option<PathBuf>,
    pub composer_timeout: Duration,
    pub reply_timeout: Duration,
}

impl ChatOptions {
    /// Timeouts clamped to sane bounds (wave 16): a zero timeout
    /// must not fail a healthy tab instantly, and an unbounded
    /// one must not wedge a turn (or overflow the poll budget).
    pub fn bounded(&self) -> Self {
        Self {
            debug_port: self.debug_port,
            evidence_dir: self.evidence_dir.clone(),
            composer_timeout: self
                .composer_timeout
                .clamp(Duration::from_secs(5), Duration::from_secs(300)),
            reply_timeout: self
                .reply_timeout
                .clamp(Duration::from_secs(10), Duration::from_secs(900)),
        }
    }
}

impl Default for ChatOptions {
    fn default() -> Self {
        Self {
            debug_port: 9222,
            evidence_dir: None,
            composer_timeout: Duration::from_secs(45),
            reply_timeout: Duration::from_secs(120),
        }
    }
}

/// One observed network response (query/fragment stripped).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NetworkEvidence {
    pub method: String,
    pub url: String,
    pub status: u64,
}

/// What a live round-trip actually observed. `reply` is `Some` only
/// when completion was proven (busy detached + stable new assistant
/// text); failures carry the exact page/network evidence instead.
#[derive(Debug, Clone, Serialize)]
pub struct ChatEvidence {
    pub site: String,
    pub url: String,
    pub prompt: String,
    pub reply: Option<String>,
    pub error: Option<String>,
    pub final_url: Option<String>,
    pub title: Option<String>,
    pub assistant_count_before: u64,
    pub assistant_count_after: u64,
    pub send_tier: Option<u64>,
    pub send_label: Option<String>,
    pub network: Vec<NetworkEvidence>,
    pub page_snippet: Option<String>,
    pub screenshot_path: Option<String>,
    pub evidence_path: Option<String>,
    pub elapsed_ms: u128,
}

fn js_str(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

/// Shared DOM helpers for generated expressions. `queryAll` also
/// understands the Playwright `:has-text("...")` suffix used by
/// MaxRouter's duckai newChat selector, so transferred maps stay
/// verbatim instead of being rewritten for CDP.
const JS_HELPERS: &str = r#"
const visible=(el)=>{const r=el.getBoundingClientRect();if(r.width<=0||r.height<=0)return false;const s=getComputedStyle(el);return s.display!=="none"&&s.visibility!=="hidden"&&Number(s.opacity)!==0;};
const queryAll=(sel)=>{if(!sel)return[];const m=sel.match(/^(.*):has-text\("([^"]*)"\)$/);if(m){const base=m[1]||"*";const want=m[2].toLowerCase();return[...document.querySelectorAll(base)].filter(el=>(el.innerText||el.textContent||"").trim().toLowerCase().includes(want));}return[...document.querySelectorAll(sel)];};
const visAll=(sel)=>queryAll(sel).filter(visible);
const matchesSel=(el,sel)=>{if(!sel)return false;const m=sel.match(/^(.*):has-text\("([^"]*)"\)$/);if(m){try{if(m[1]&&!el.matches(m[1]))return false;}catch(e){return false;}return (el.innerText||el.textContent||"").trim().toLowerCase().includes(m[2].toLowerCase());}try{return el.matches(sel);}catch(e){return false;}};
"#;

fn state_expr(map: &SelectorMap) -> String {
    // Slot counts for every mapped slot feed selector-drift health
    // (maps::MapHealthTracker); the banner scan gathers structural
    // quota/login/verification evidence (short container near the
    // composer holding an action control) for
    // accounts::classify_gate_banner. Wave 20 monitor cycle: Duck.ai's
    // live-observed challenge ("complete the following challenge to
    // confirm this prompt was made by a human / Select all squares",
    // evidence/website-chat) matched no gate phrase and its square
    // controls carry no verify/continue action label, so only the
    // post-send HTTP 418 was caught. Strong challenge phrases now
    // gather the banner without an action label; Rust classification
    // still requires short + near-composer + not-contains-composer.
    // Detection only: it clicks
    // nothing and reads no cookies/storage.
    let slot_counts = maps::selector_map_slots(map)
        .into_iter()
        .map(|(slot, selector)| match selector {
            Some(sel) => format!("{slot}:visAll({}).length", js_str(sel)),
            None => format!("{slot}:null"),
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "(()=>{{{JS_HELPERS}\
         const asst=queryAll({assistant});\
         const errs=visAll({error});\
         const composers=visAll({composer});\
         const gatePhrases=['guest quota','quota exceeded','quota exhausted','out of messages','out of credits','limit reached','rate limit','usage limit','daily limit','message limit','credits exhausted','insufficient credits','too many requests','sign in to continue','log in to continue','please sign in','please log in','login required','sign in required','session expired','signed out','logged out','terms of service','accept the terms','agree to the terms','verify you are human',\"verify you're human\",'checking your browser','human verification','identity verification','are you a robot','security verification','captcha','complete the following challenge','made by a human','select all squares','bots use duckduckgo'];\
         const strongGatePhrases=['complete the following challenge','made by a human','select all squares','verify you are human',\"verify you're human\",'are you a robot'];\
         const actionPhrases=['continue with google','sign in','log in','login','upgrade','subscribe','get more','verify','accept','agree','continue'];\
         let banner=null;\
         for(const el of document.querySelectorAll('div,section,[role=\"alert\"]')){{\
           if(!visible(el))continue;\
           const text=(el.innerText||'').trim().replace(/\\s+/g,' ');\
           if(text.length<10||text.length>220)continue;\
           const lower=text.toLowerCase();\
           if(!gatePhrases.some(ph=>lower.includes(ph)))continue;\
           const actions=[...el.querySelectorAll('button,a,[role=\"button\"]')].filter(a=>visible(a)&&!a.matches(':disabled')&&a.getAttribute('aria-disabled')!=='true').slice(0,8).map(a=>((a.getAttribute('aria-label')||a.innerText||'').trim().slice(0,120)));\
           if(!strongGatePhrases.some(ph=>lower.includes(ph))&&!actions.some(a=>actionPhrases.some(ph=>a.toLowerCase().includes(ph))))continue;\
           const rect=el.getBoundingClientRect();\
           const near=composers.some(c=>{{const cr=c.getBoundingClientRect();const gy=Math.max(0,Math.max(rect.top,cr.top)-Math.min(rect.bottom,cr.bottom));return gy<320;}});\
           if(!near)continue;\
           const cand={{text,actions,nearComposer:true,insideDialogOrNav:!!el.closest('dialog,nav,header,aside,[role=\"dialog\"]'),containsComposer:composers.some(c=>el.contains(c))}};\
           if(!banner||text.length<banner.text.length)banner=cand;\
         }}\
         const rawAssistant=asst.length?(asst[asst.length-1].innerText||'').trim():'';\
         return JSON.stringify({{\
           url:location.href.slice(0,4096),title:document.title.slice(0,300),\
           composerVisible:composers.length,\
           assistantCount:asst.length,\
           assistantText:rawAssistant.slice(0,262144),\
           assistantTextTruncated:rawAssistant.length>262144,\
           busyVisible:visAll({busy}).length,\
           captchaFrame:[...document.querySelectorAll('iframe')].some(f=>visible(f)&&/captcha|hcaptcha|recaptcha|turnstile/i.test((f.src||'')+' '+(f.title||''))),\
           errorText:errs.length?(errs[0].innerText||'').trim().slice(0,2000):'',\
           slotCounts:{{{slot_counts}}},\
           banner,\
           bodySnippet:(document.body?document.body.innerText:'').slice(0,600)\
         }});}})()",
        assistant = js_str(&map.assistant),
        error = map.error.as_deref().map(js_str).unwrap_or_else(|| "null".into()),
        composer = js_str(&map.composer),
        busy = map.busy.as_deref().map(js_str).unwrap_or_else(|| "null".into()),
        slot_counts = slot_counts,
    )
}

/// Slot observations from one state read, for drift health. A slot
/// the map does not define is omitted; a missing count for a mapped
/// slot is `None` (unknown, never clear).
fn slot_observations(
    state: &serde_json::Value,
    map: &SelectorMap,
) -> Vec<maps::SlotObservation> {
    maps::selector_map_slots(map)
        .into_iter()
        .filter(|(_, selector)| selector.is_some())
        .map(|(slot, _)| {
            maps::SlotObservation::new(
                slot,
                state["slotCounts"][slot].as_u64().map(|n| n as usize),
            )
        })
        .collect()
}

/// Structural gate (quota/login/verification) visible in one state
/// read: the reviewed error element first, then the banner scan.
/// Returns the stop plus which evidence named it. Chat content is
/// never consulted.
fn gate_stop_from_state(
    site_id: &str,
    state: &serde_json::Value,
) -> Option<(AgentSiteStop, &'static str)> {
    let error_text = state["errorText"].as_str().unwrap_or("");
    if let Some(stop) = drivers::classify_site_stop_error_text(error_text) {
        return Some((stop, "error-element"));
    }
    let banner = &state["banner"];
    // A container that also contains the composer is whole-panel
    // shape (wave 11): after typing, its text can include our own
    // prompt, so it never counts as gate evidence.
    if banner.is_object() && banner["containsComposer"].as_bool() != Some(true) {
        let evidence = accounts::BannerEvidence {
            text: banner["text"].as_str().unwrap_or("").to_string(),
            action_labels: banner["actions"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            action_enabled: true,
            near_composer: banner["nearComposer"].as_bool().unwrap_or(false),
            composer_anchor_present: state["composerVisible"].as_u64().unwrap_or(0) >= 1,
            read_ok: true,
            inside_dialog_or_nav: banner["insideDialogOrNav"].as_bool().unwrap_or(false),
            contains_composer: banner["containsComposer"].as_bool().unwrap_or(false),
        };
        if let Ok(gate) = accounts::classify_gate_banner(site_id, &evidence) {
            let stop = match gate {
                accounts::GateClassification::VerificationNeeded => {
                    Some(AgentSiteStop::Challenge)
                }
                accounts::GateClassification::GuestQuota
                | accounts::GateClassification::LimitQuota => Some(AgentSiteStop::Quota),
                accounts::GateClassification::LoginRequired => {
                    Some(AgentSiteStop::LoginRequired)
                }
                accounts::GateClassification::TermsGate => {
                    Some(AgentSiteStop::TermsGate)
                }
                _ => None,
            };
            if let Some(stop) = stop {
                return Some((stop, "banner"));
            }
        }
    }
    None
}

/// Full pre-dispatch gate for one state read (wave 11): quota /
/// login / verification must be judged BEFORE typing and again
/// before the send click, including hard structural signals the
/// banner scan alone misses — a CAPTCHA frame beside a visible
/// composer, a challenge/login URL, or a tab that is not on the
/// site's https surface at all (a generic `textarea` composer on
/// another site must never receive the prompt). Returns the stop
/// plus which evidence named it; `None` is proven clear to type.
fn pre_dispatch_gate(
    site_id: &str,
    state: &serde_json::Value,
) -> Option<(AgentSiteStop, &'static str)> {
    if state["captchaFrame"].as_bool() == Some(true) {
        return Some((AgentSiteStop::Challenge, "captcha-frame"));
    }
    if let Some(gate) = gate_stop_from_state(site_id, state) {
        return Some(gate);
    }
    // Missing/empty/non-string URL is unknown, not clear (wave 15):
    // a state read that cannot name its own surface must never
    // receive the prompt on the assumption it is the site tab.
    let Some(url) = state["url"].as_str().filter(|u| !u.trim().is_empty()) else {
        return Some((AgentSiteStop::LoginRequired, "url-unknown"));
    };
    if !one_browser::tab_matches_site(url, site_id) {
        // Off the site's https surface: a known login host is a
        // login wall; anything else is treated the same hard stop
        // (nothing typed, tab left exactly as-is for Ali).
        return Some((AgentSiteStop::LoginRequired, "off-site-tab"));
    }
    // More than one visible composer is ambiguous drift (wave
    // 16): the fill path refuses it too, but the gate must name
    // it before anything is typed into a guessed control.
    if state["composerVisible"].as_u64().is_some_and(|n| n > 1) {
        return Some((AgentSiteStop::SiteError, "ambiguous-composer"));
    }
    // A generation already running in this tab (wave 15): typing
    // now would queue into / collide with the previous turn and
    // the send control may be Stop. Wait is the caller's poll
    // loop; at this gate it is a hard stop, nothing typed.
    if state["busyVisible"].as_u64().is_some_and(|n| n >= 1) {
        return Some((AgentSiteStop::SiteError, "busy-before-dispatch"));
    }
    None
}

/// Mid-turn conversation integrity (wave 11): the assistant count
/// dropping below the pre-send baseline, or the tab leaving the
/// site's https surface mid-turn, means the conversation being
/// read is no longer the one the prompt was dispatched into.
/// The outcome is unknown — never resent, never read as a reply.
fn turn_integrity_broken(
    site_id: &str,
    baseline_count: u64,
    state: &serde_json::Value,
) -> Option<&'static str> {
    if state["assistantCount"].as_u64().unwrap_or(0) < baseline_count {
        return Some("assistant count dropped below the pre-send baseline");
    }
    // Missing URL mid-turn is also broken integrity (wave 15):
    // the surface being read can no longer be proven to be the
    // conversation the prompt was dispatched into.
    let Some(url) = state["url"].as_str().filter(|u| !u.trim().is_empty()) else {
        return Some("tab URL unreadable mid-turn");
    };
    if !one_browser::tab_matches_site(url, site_id) {
        return Some("tab left the site surface mid-turn");
    }
    None
}

/// Fill the composer. With `force`, our own exact prompt already in
/// the composer is cleared and re-inserted so framework input
/// handlers fire — the cold-profile case where a pre-hydration fill
/// left text in the DOM but Send disabled (wave 7). Force never
/// touches any other text: a foreign draft still fails closed.
fn fill_expr(map: &SelectorMap, prompt: &str, force: bool) -> String {
    format!(
        "(()=>{{{JS_HELPERS}\
         const els=visAll({composer});\
         if(!els.length)return JSON.stringify({{status:'NO_COMPOSER'}});\
         if(els.length>1)return JSON.stringify({{status:'AMBIGUOUS_COMPOSER',count:els.length}});\
         const el=els[0];const prompt={prompt};\
         const cur=(el.value!==undefined?el.value:el.innerText)||'';\
         if(cur.trim()&&cur.trim()!==prompt.trim())return JSON.stringify({{status:'DRAFT_PRESENT',value:cur.slice(0,200)}});\
         el.focus();\
         if({force}&&cur.trim()===prompt.trim()){{\
           if(el.select)el.select();\
           else{{const r=document.createRange();r.selectNodeContents(el);const s=getSelection();s.removeAllRanges();s.addRange(r);}}\
           document.execCommand('delete',false,null);\
         }}\
         const afterClear=(el.value!==undefined?el.value:el.innerText)||'';\
         if(afterClear.trim()!==prompt.trim()){{document.execCommand('insertText',false,prompt);}}\
         let val=(el.value!==undefined?el.value:el.innerText)||'';\
         if(!val.includes(prompt)){{\
           const proto=el.tagName==='TEXTAREA'?HTMLTextAreaElement.prototype:HTMLInputElement.prototype;\
           const setter=Object.getOwnPropertyDescriptor(proto,'value');\
           if(setter&&setter.set){{setter.set.call(el,prompt);el.dispatchEvent(new Event('input',{{bubbles:true}}));el.dispatchEvent(new Event('change',{{bubbles:true}}));}}\
           val=(el.value!==undefined?el.value:el.innerText)||'';\
         }}\
         return JSON.stringify({{status:val.trim()===prompt.trim()?'OK':'FILL_NOT_VERIFIED',value:val.slice(0,500)}});}})()",
        composer = js_str(&map.composer),
        prompt = js_str(prompt),
        force = force,
    )
}

/// Read-only re-read of the composer value (wave 7): distinguishes
/// our prompt still present from hydration having wiped it, a
/// foreign draft, or the composer being mid re-render. Feeds
/// [`drivers::ComposerFillGuard`]; never edits anything.
fn verify_composer_expr(map: &SelectorMap, prompt: &str) -> String {
    format!(
        "(()=>{{{JS_HELPERS}\
         const els=visAll({composer});\
         if(!els.length)return JSON.stringify({{status:'NO_COMPOSER'}});\
         if(els.length>1)return JSON.stringify({{status:'AMBIGUOUS_COMPOSER',count:els.length}});\
         const el=els[0];const prompt={prompt};\
         const val=(el.value!==undefined?el.value:el.innerText)||'';\
         const status=val.trim()===prompt.trim()?'PROMPT_PRESENT':(val.trim()?'OTHER_DRAFT':'EMPTY');\
         return JSON.stringify({{status,value:val.slice(0,200)}});}})()",
        composer = js_str(&map.composer),
        prompt = js_str(prompt),
    )
}

fn composer_value(status: Option<&str>) -> drivers::ComposerValue {
    match status {
        Some("PROMPT_PRESENT") => drivers::ComposerValue::PromptPresent,
        Some("EMPTY") => drivers::ComposerValue::Empty,
        Some("OTHER_DRAFT") => drivers::ComposerValue::OtherDraft,
        Some("AMBIGUOUS_COMPOSER") => drivers::ComposerValue::Ambiguous,
        _ => drivers::ComposerValue::Missing,
    }
}

/// Send resolution tiers, mirroring MaxRouter `ui.mjs`
/// `resolveSendControl`: 0 = map selector, 1 = aria-label "Send",
/// 2 = "Ask"/"Send message"/"Submit"/"Send prompt", 3 = submit
/// control of the composer's own form. Candidates must sit in the
/// composer neighbourhood and must not match the map's
/// newChat/busy/modelTrigger selectors. Exactly one enabled
/// candidate in the best tier is clicked, exactly once; duplicates
/// fail ambiguous and a disabled control is never clicked.
fn send_expr(map: &SelectorMap) -> String {
    // Wave 16: candidates are counted, not collected. A page
    // with tens of thousands of buttons must not produce an
    // unbounded candidate summary, and ambiguity is judged from
    // exact per-tier enabled counts. Exactly one enabled
    // candidate in the best tier is clicked, exactly once.
    // A candidate inside a dialog/nav/header/aside is page
    // chrome (e.g. a sign-in dialog's submit), never the
    // composer's send control, even if geometrically near.
    format!(
        "(()=>{{{JS_HELPERS}\
         const composers=visAll({composer});\
         if(composers.length!==1)return JSON.stringify({{status:'NO_COMPOSER',count:composers.length}});\
         const excludes=[{new_chat},{busy},{model_trigger}];\
         const near=(node,rect)=>composers.some((c)=>{{if(c.form&&node.form===c.form)return true;let a=c.parentElement;for(let d=0;a&&d<5;d++,a=a.parentElement)if(a.contains(node))return true;const cr=c.getBoundingClientRect();const gx=Math.max(0,Math.max(rect.left,cr.left)-Math.min(rect.right,cr.right));const gy=Math.max(0,Math.max(rect.top,cr.top)-Math.min(rect.bottom,cr.bottom));return gx<700&&gy<220;}});\
         const tiers=[0,1,2,3].map(()=>({{enabled:0,disabled:0,node:null,label:''}}));\
         const summary=[];\
         for(const node of document.querySelectorAll('button,input[type=\"submit\"],[role=\"button\"]')){{\
           if(!visible(node))continue;\
           if(node.closest('dialog,nav,header,aside,[role=\"dialog\"]'))continue;\
           if(excludes.some(sel=>matchesSel(node,sel)))continue;\
           const label=(node.getAttribute('aria-label')||'').trim().toLowerCase().slice(0,120);\
           let tier=null;\
           if(matchesSel(node,{send}))tier=0;\
           else if(label==='send')tier=1;\
           else if(['ask','send message','submit','send prompt'].includes(label))tier=2;\
           else if(node.type==='submit'&&composers.some(c=>c.form&&node.form===c.form))tier=3;\
           if(tier===null)continue;\
           const rect=node.getBoundingClientRect();\
           if(!near(node,rect))continue;\
           const disabled=node.matches(':disabled')||node.getAttribute('aria-disabled')==='true';\
           if(summary.length<16)summary.push({{tier,label,disabled}});\
           if(disabled)tiers[tier].disabled++;\
           else{{tiers[tier].enabled++;if(tiers[tier].enabled===1){{tiers[tier].node=node;tiers[tier].label=label;}}}}\
         }}\
         const best=tiers.findIndex(t=>t.enabled+t.disabled>0);\
         if(best<0)return JSON.stringify({{status:'NO_SEND',candidates:summary}});\
         if(tiers[best].enabled===0)return JSON.stringify({{status:'SEND_DISABLED',tier:best,candidates:summary}});\
         if(tiers[best].enabled>1)return JSON.stringify({{status:'AMBIGUOUS_SEND',tier:best,count:tiers[best].enabled,candidates:summary}});\
         tiers[best].node.click();\
         return JSON.stringify({{status:'OK',tier:best,label:tiers[best].label,candidates:summary}});}})()",
        composer = js_str(&map.composer),
        send = js_str(&map.send),
        new_chat = map.new_chat.as_deref().map(js_str).unwrap_or_else(|| "null".into()),
        busy = map.busy.as_deref().map(js_str).unwrap_or_else(|| "null".into()),
        model_trigger = map.model_trigger.as_deref().map(js_str).unwrap_or_else(|| "null".into()),
    )
}

fn sanitize_url(url: &str) -> String {
    // Same rule as one_browser::sanitize_url: query/fragment and
    // userinfo credentials never reach evidence or logs.
    crate::one_browser::sanitize_url(url)
}

/// Extract (method, sanitized url, status) for every completed
/// response, plus loading failures as status 0. Only responses with
/// status >= 400 (or failures) are kept as evidence, except the
/// site's own chat POSTs which are kept at any status.
/// HTTP method as evidence: a bounded known token only (wave
/// 16). A page-controlled method string must not ride unbounded
/// or with control characters into evidence/monitor lines.
fn evidence_method(raw: Option<&str>) -> String {
    match raw.map(|m| m.trim().to_ascii_uppercase()).as_deref() {
        Some(m @ ("GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS")) => {
            m.to_string()
        }
        _ => "OTHER".to_string(),
    }
}

fn network_evidence(events: &[serde_json::Value], site_url: &str) -> Vec<NetworkEvidence> {
    let mut requests: HashMap<String, (String, String)> = HashMap::new();
    let mut out = Vec::new();
    // Origin = scheme://host (the chat POST path differs from the
    // page path, e.g. gemma page /chat vs POST /api/chat/guest).
    let origin = {
        let rest = site_url.split("://").nth(1).unwrap_or(site_url);
        let host = rest.split('/').next().unwrap_or("");
        let scheme = site_url.split("://").next().unwrap_or("https");
        format!("{scheme}://{host}")
    };
    for ev in events {
        match ev["method"].as_str() {
            Some("Network.requestWillBeSent") => {
                let p = &ev["params"];
                if let (Some(id), Some(url)) = (p["requestId"].as_str(), p["request"]["url"].as_str()) {
                    let method = evidence_method(p["request"]["method"].as_str());
                    requests.insert(id.to_string(), (method, sanitize_url(url)));
                }
            }
            Some("Network.responseReceived") => {
                let p = &ev["params"];
                let status = p["response"]["status"].as_u64().unwrap_or(0);
                let url = p["response"]["url"].as_str().map(sanitize_url).unwrap_or_default();
                let method = p["requestId"]
                    .as_str()
                    .and_then(|id| requests.get(id))
                    .map(|(m, _)| m.clone())
                    .unwrap_or_else(|| "OTHER".into());
                // Exact origin, not a prefix: https://duck.ai.evil.com
                // must not count as the site's own POST (wave 12).
                let own_post = method == "POST"
                    && (url == origin
                        || url
                            .strip_prefix(&origin)
                            .is_some_and(|rest| rest.starts_with('/')));
                if status >= 400 || own_post {
                    out.push(NetworkEvidence { method, url, status });
                }
            }
            Some("Network.loadingFailed") => {
                let p = &ev["params"];
                if let Some((method, url)) =
                    p["requestId"].as_str().and_then(|id| requests.get(id))
                {
                    out.push(NetworkEvidence { method: method.clone(), url: url.clone(), status: 0 });
                }
            }
            _ => {}
        }
    }
    out.dedup();
    if out.len() > 64 {
        // Refusal evidence (own POST answered 418/429/403) must not
        // be crowded out by earlier telemetry failures (wave 12).
        let mut kept: Vec<NetworkEvidence> = out
            .iter()
            .filter(|n| {
                n.method == "POST" && matches!(n.status, 403 | 418 | 429)
            })
            .cloned()
            .collect();
        for n in out {
            if kept.len() >= 64 {
                break;
            }
            if !kept.contains(&n) {
                kept.push(n);
            }
        }
        kept.truncate(64);
        return kept;
    }
    out
}

/// A site refusing the chat POST itself (Duck.ai HTTP 418 on
/// bundled Chromium / this network is the known shape): an own-origin
/// POST answered 418/429, or 403 on a chat path. Telemetry failures
/// on other hosts and loading failures never count.
fn site_refusal(network: &[NetworkEvidence], site_url: &str) -> Option<NetworkEvidence> {
    let site_host = one_browser::url_host(site_url)?;
    network
        .iter()
        .find(|n| {
            // Exact host or a subdomain of it (a chat API on
            // api.<site> refusing is still the site refusing);
            // suffix look-alikes never count (wave 16).
            let host_ok = one_browser::url_host(&n.url).is_some_and(|h| {
                let h = h.trim_end_matches('.');
                h == site_host || h.ends_with(&format!(".{site_host}"))
            });
            n.method == "POST"
                && host_ok
                && (n.status == 418
                    || n.status == 429
                    || (n.status == 403 && n.url.to_lowercase().contains("chat")))
        })
        .cloned()
}

fn parse_state(v: &serde_json::Value) -> Result<serde_json::Value, String> {
    let text = v.as_str().ok_or("page state was not a string")?;
    serde_json::from_str(text).map_err(|e| format!("page state parse: {e}"))
}

/// Resolve the effective map, enforcing fail-closed rules before any
/// browser is touched.
fn resolve_map(site: &Site, supplied: Option<&SelectorMap>) -> Result<SelectorMap, String> {
    if !site.mapped {
        return Err(format!(
            "BROWSER_MAPPING_REQUIRED: {} fails closed ({})",
            site.id, site.note
        ));
    }
    if site.id == "deepseek" {
        return Err(
            "LOGIN_GATED_MANUAL_SIGNIN_REQUIRED: deepseek is login-gated with a structural \
             driver in MaxRouter and no CSS selector map; guest chat fails closed and \
             sign-in is never automated"
                .into(),
        );
    }
    if let Some(map) = supplied {
        // A caller-supplied map must be exactly the reviewed
        // builtin map (wave 15): validation alone (wave 11) let a
        // merely well-formed substitute map bypass selector-drift
        // health entirely, because health is judged against the
        // builtin. Any deviation is SELECTOR_MAP_DRIFT, reported
        // by slot, never repaired or silently accepted.
        // Validation never promotes a candidate site — unmapped
        // sites refused above.
        maps::assert_map_matches_builtin(site.id, map)?;
        return Ok(map.clone());
    }
    maps::builtin_selector_map(site.id).ok_or_else(|| {
        format!(
            "BROWSER_MAPPING_REQUIRED: {} needs a reviewed selector map; refusing to guess selectors",
            site.id
        )
    })
}

/// Chat through a website model, returning full live evidence.
/// Fail-closed unless the site is a mapped guest site (or a reviewed
/// map is supplied for one) AND a browser is reachable.
///
/// One-shot path (wave 16): the site's ONE tab in the ONE
/// already-running browser, planned exactly like the gateway
/// transport. The previous shape discovered the *first* page
/// target and navigated it to the site — that could hijack
/// whatever tab Ali had open (including a sign-in tab) and
/// destroyed its conversation. Now: reuse the site's existing
/// tab without navigating (same conversation continues), create
/// the site's one tab in that same browser only when none
/// exists, and never touch any other tab. A created tab is
/// already at the site URL, so no navigation is needed either.
pub fn website_chat_evidence(
    site_id: &str,
    prompt: &str,
    map: Option<&SelectorMap>,
    options: &ChatOptions,
) -> Result<ChatEvidence, String> {
    // Fail closed before any browser is touched.
    let site = sites()
        .into_iter()
        .find(|s| s.id == site_id)
        .ok_or_else(|| format!("unknown site: {site_id}"))?;
    resolve_map(&site, map)?;
    if prompt.trim().is_empty() {
        return Err("empty prompt".into());
    }
    if prompt.len() > 1_000_000 {
        return Err("prompt exceeds the 1 MB bound; nothing was typed".into());
    }
    let tabs = one_browser::list_tabs(options.debug_port).map_err(|e| {
        format!(
            "BROWSER_UNAVAILABLE: no running browser on CDP port {} ({e});              the one browser is started by the unified binary, never a second one here",
            options.debug_port
        )
    })?;
    let detail = one_browser::plan_tab_detailed(&tabs, site_id, None)?;
    let tab = match detail.plan {
        one_browser::TabPlan::Reuse(tab) => tab,
        one_browser::TabPlan::Create { url, .. } => {
            one_browser::create_tab(options.debug_port, &url)?
        }
    };
    let ws_url = tab.web_socket_debugger_url.clone().ok_or_else(|| {
        format!(
            "BROWSER_TAB_STALE: {site_id} tab has no CDP websocket URL;              nothing was dispatched"
        )
    })?;
    website_chat_on_tab(site_id, prompt, map, options, &ws_url, false)
}

/// One chat turn on an already-chosen tab (`ws_url` = that tab's CDP
/// endpoint in the ONE browser). With `navigate: false` the tab is
/// left exactly where it is — the same conversation continues; the
/// reviewed composer must already be (or become) visible there, and a
/// login/verification wall on that tab fails closed with its exact
/// code instead of being navigated away from or bypassed.
pub fn website_chat_on_tab(
    site_id: &str,
    prompt: &str,
    map: Option<&SelectorMap>,
    options: &ChatOptions,
    ws_url: &str,
    navigate: bool,
) -> Result<ChatEvidence, String> {
    let started = Instant::now();
    let site = sites()
        .into_iter()
        .find(|s| s.id == site_id)
        .ok_or_else(|| format!("unknown site: {site_id}"))?;
    let map = resolve_map(&site, map)?;
    if prompt.trim().is_empty() {
        return Err("empty prompt".into());
    }
    if prompt.len() > 1_000_000 {
        return Err("prompt exceeds the 1 MB bound; nothing was typed".into());
    }
    let bounded_options = options.bounded();
    let options = &bounded_options;

    let mut evidence = ChatEvidence {
        site: site.id.to_string(),
        url: site.url.to_string(),
        prompt: prompt.to_string(),
        reply: None,
        error: None,
        final_url: None,
        title: None,
        assistant_count_before: 0,
        assistant_count_after: 0,
        send_tier: None,
        send_label: None,
        network: Vec::new(),
        page_snippet: None,
        screenshot_path: None,
        evidence_path: None,
        elapsed_ms: 0,
    };

    // A tab whose CDP websocket no longer answers is stale, and
    // provably nothing was dispatched: the transport may rebind to
    // the site's tab in the same browser and retry once.
    let mut cdp = WsClient::connect(ws_url).map_err(|e| {
        format!("BROWSER_TAB_STALE: CDP connect to the {site_id} tab failed ({e}); nothing was dispatched")
    })?;

    // Inner closure so every failure path still captures evidence.
    let run = |cdp: &mut WsClient, evidence: &mut ChatEvidence| -> Result<String, String> {
        let stale = |e: String| {
            format!("BROWSER_TAB_STALE: {e}; nothing was dispatched")
        };
        cdp.call("Page.enable", serde_json::json!({})).map_err(stale)?;
        cdp.call("Runtime.enable", serde_json::json!({})).map_err(stale)?;
        cdp.call("Network.enable", serde_json::json!({})).map_err(stale)?;
        if navigate {
            cdp.call("Page.navigate", serde_json::json!({"url": site.url}))
                .map_err(stale)?;
        }

        // Wait for exactly the reviewed composer to become visible
        // (hydration can take ~10 s on gemma; never type blind). A
        // login/verification/CAPTCHA wall on this tab is a hard stop
        // with its exact code — never bypassed, never navigated away
        // from, and no second browser/tab is opened around it.
        let deadline = Instant::now() + options.composer_timeout;
        let mut state;
        let mut polls = 0u32;
        // Selector-drift health across polls: a fatal observation
        // blocks dispatch at once, but is only declared drift when
        // persistent (hydration transients recover).
        let mut health_tracker = maps::MapHealthTracker::new(3);
        // Drift health is judged against the builtin reviewed map.
        // resolve_map (wave 15) guarantees the effective map IS the
        // builtin, so health is always judged — a supplied
        // substitute can no longer skip it.
        loop {
            std::thread::sleep(Duration::from_millis(750));
            polls += 1;
            state = parse_state(&cdp.eval(&state_expr(&map))?)?;
            if state["composerVisible"].as_u64().unwrap_or(0) >= 1 {
                let before_deadline = Instant::now() < deadline;
                match health_tracker.observe(site.id, &slot_observations(&state, &map)) {
                    Ok(health) => match health.gate(before_deadline) {
                        maps::DriftGate::Allow => {
                            // Previous generation still running:
                            // wait it out in this tab until the
                            // deadline, then the pre-dispatch gate
                            // refuses; never type into a busy turn.
                            if state["busyVisible"].as_u64().is_some_and(|n| n >= 1)
                                && before_deadline
                            {
                                continue;
                            }
                            break;
                        }
                        maps::DriftGate::Retry => continue,
                        maps::DriftGate::Refuse => {
                            let fatal: Vec<String> = health
                                .issues
                                .iter()
                                .filter(|i| i.severity == maps::MapIssueSeverity::Fatal)
                                .map(|i| format!("{}:{}", i.slot, i.kind))
                                .collect();
                            return Err(format!(
                                "SELECTOR_MAP_DRIFT: {} selector map health {:?}                                  ({}; fingerprint {}); nothing was typed or sent",
                                site.id,
                                health.status,
                                fatal.join(", "),
                                health.fingerprint
                            ));
                        }
                    },
                    // A health-evaluation error is Unknown, not
                    // clear (wave 15): re-poll until the deadline,
                    // then refuse with nothing typed.
                    Err(e) if before_deadline => {
                        let _ = e;
                        continue;
                    }
                    Err(e) => {
                        return Err(format!(
                            "SELECTOR_MAP_DRIFT: {} selector map health unreadable                              ({e}); nothing was typed or sent",
                            site.id
                        ));
                    }
                }
            }
            if polls >= 4 {
                let signals = one_browser::PageSignals {
                    url: state["url"].as_str().unwrap_or("").to_string(),
                    title: state["title"].as_str().unwrap_or("").to_string(),
                    visible_text: state["bodySnippet"].as_str().unwrap_or("").to_string(),
                    composer_visible: Some(false),
                    login_control_visible: false,
                    captcha_frame_present: state["captchaFrame"].as_bool().unwrap_or(false),
                    error_text: {
                        let err = state["errorText"].as_str().unwrap_or("");
                        let banner = state["banner"]["text"].as_str().unwrap_or("");
                        let text = if err.is_empty() { banner } else { err };
                        (!text.is_empty()).then(|| text.to_string())
                    },
                };
                let assessment = one_browser::classify_page(site.id, &signals);
                if assessment.state.is_blocking() {
                    let stop = match assessment.state {
                        one_browser::PageState::LoginRequired => AgentSiteStop::LoginRequired,
                        one_browser::PageState::QuotaExhausted => AgentSiteStop::Quota,
                        one_browser::PageState::RateLimited => AgentSiteStop::RateLimited,
                        _ => AgentSiteStop::Challenge,
                    };
                    return Err(format!(
                        "{}: {} tab is behind a {} wall (url={} markers={:?}); \
                         nothing was typed or sent — {}",
                        stop.code(),
                        site.id,
                        assessment.state.code(),
                        sanitize_url(signals.url.as_str()),
                        assessment.matched_markers,
                        stop.human_action(),
                    ));
                }
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "BROWSER_MAPPING_STALE: composer {:?} not visible on {} within {:?} \
                     (url={} title={:?} snippet={:?}); failing closed",
                    map.composer,
                    site.url,
                    options.composer_timeout,
                    state["url"].as_str().unwrap_or(""),
                    state["title"].as_str().unwrap_or(""),
                    state["bodySnippet"].as_str().unwrap_or(""),
                ));
            }
        }
        // Short hydration settle before typing (MaxRouter: a
        // pre-hydration fill can be wiped; refills below are
        // pre-submit only, a dispatched turn is never resent).
        std::thread::sleep(Duration::from_secs(2));
        state = parse_state(&cdp.eval(&state_expr(&map))?)?;
        // Pre-dispatch gate: a quota/login/verification banner or
        // reviewed error element already visible means nothing is
        // typed or sent into the wall (previously only a *new*
        // error after dispatch was classified).
        if let Some((stop, evidence_kind)) = pre_dispatch_gate(site.id, &state) {
            return Err(format!(
                "{}: {} {evidence_kind} reports a gate before dispatch                  (url={}); nothing was typed or sent — {}",
                stop.code(),
                site.id,
                sanitize_url(state["url"].as_str().unwrap_or("")),
                stop.human_action(),
            ));
        }
        evidence.assistant_count_before = state["assistantCount"].as_u64().unwrap_or(0);
        let baseline_count = evidence.assistant_count_before;
        let baseline_error = state["errorText"].as_str().unwrap_or("").to_string();
        evidence.final_url = state["url"].as_str().map(sanitize_url);
        evidence.title = state["title"].as_str().map(|s| s.to_string());

        // Fill + settle-verify + send, refilling only before any
        // dispatch (wave 7 cold-profile fix). A fill that verifies
        // against the raw DOM is not proof: on a cold profile the
        // composer can appear before hydration, which then wipes
        // the text or never registers it, leaving Send disabled
        // (wave-6 SEND_DISABLED; the warm second attempt worked).
        // The guard therefore requires the prompt to survive spaced
        // re-reads before Send, and a disabled Send re-checks the
        // composer and refills (bounded) instead of only polling
        // Send. A dispatched turn is never resent.
        let mut guard = drivers::ComposerFillGuard::new(8, 2);
        let fill_deadline =
            Instant::now() + options.composer_timeout.max(Duration::from_secs(45));
        let mut force_next = false;
        let mut last_status = String::new();
        'fill_send: loop {
            if Instant::now() >= fill_deadline {
                return Err(format!(
                    "BROWSER_MAPPING_STALE: composer fill/send not usable after {} refill(s) \
                     ({last_status}); failing closed",
                    guard.refills_used()
                ));
            }
            // Gate re-check immediately before typing (wave 11),
            // on every fill attempt: a wall that appeared during
            // hydration/refills stops the turn with nothing typed
            // into it.
            state = parse_state(&cdp.eval(&state_expr(&map))?)?;
            if let Some((stop, evidence_kind)) = pre_dispatch_gate(site.id, &state) {
                return Err(format!(
                    "{}: {} {evidence_kind} reports a gate before typing                      (url={}); nothing was typed or sent — {}",
                    stop.code(),
                    site.id,
                    sanitize_url(state["url"].as_str().unwrap_or("")),
                    stop.human_action(),
                ));
            }
            // Drift re-check immediately before typing (wave 15):
            // health was judged when the composer first appeared;
            // a slot that drifted during the hydration settle /
            // refills must block this fill, not be typed into.
            // Retry is bounded by fill_deadline at the loop top.
            match health_tracker.observe(site.id, &slot_observations(&state, &map)) {
                Ok(health) => match health.gate(Instant::now() < fill_deadline) {
                    maps::DriftGate::Allow => {}
                    maps::DriftGate::Retry => {
                        std::thread::sleep(Duration::from_millis(750));
                        continue 'fill_send;
                    }
                    maps::DriftGate::Refuse => {
                        return Err(format!(
                            "SELECTOR_MAP_DRIFT: {} selector map health {:?}                              before typing (fingerprint {}); nothing was typed or sent",
                            site.id, health.status, health.fingerprint
                        ));
                    }
                },
                Err(e) => {
                    return Err(format!(
                        "SELECTOR_MAP_DRIFT: {} selector map health unreadable                          before typing ({e}); nothing was typed or sent",
                        site.id
                    ));
                }
            }
            let r = parse_state(&cdp.eval(&fill_expr(&map, prompt, force_next))?)?;
            force_next = false;
            last_status = r.to_string();
            match r["status"].as_str() {
                Some("OK") => {
                    guard.on_fill_verified();
                }
                Some("DRAFT_PRESENT") => {
                    return Err(format!(
                        "BROWSER_PREFLIGHT_COMPOSER_NOT_EMPTY: composer already holds a draft \
                         ({:?}); nothing was edited or sent",
                        r["value"].as_str().unwrap_or("")
                    ));
                }
                Some("AMBIGUOUS_COMPOSER") => {
                    return Err(format!(
                        "BROWSER_MAPPING_AMBIGUOUS: {} visible composers match {:?}; failing closed",
                        r["count"].as_u64().unwrap_or(0),
                        map.composer
                    ));
                }
                // NO_COMPOSER / FILL_NOT_VERIFIED mid-hydration:
                // bounded retry until the deadline.
                _ => {
                    std::thread::sleep(Duration::from_secs(1));
                    continue 'fill_send;
                }
            }
            // Settle-verify: the prompt must still be there on
            // consecutive spaced re-reads before Send is tried.
            loop {
                std::thread::sleep(Duration::from_millis(750));
                let v = parse_state(&cdp.eval(&verify_composer_expr(&map, prompt))?)?;
                last_status = v.to_string();
                match guard.on_settle_verify(composer_value(v["status"].as_str())) {
                    drivers::FillAction::VerifySettle => continue,
                    drivers::FillAction::ProceedToSend => break,
                    drivers::FillAction::Refill { force } => {
                        force_next = force;
                        continue 'fill_send;
                    }
                    drivers::FillAction::FailClosed(why) => {
                        return Err(format!(
                            "BROWSER_MAPPING_STALE: {why} ({last_status}); failing closed"
                        ));
                    }
                    _ => continue,
                }
            }
            // Resolve + click Send exactly once (tiers mirror
            // MaxRouter). Disabled/absent Send re-checks the
            // composer via the guard instead of blind polling.
            // Final gate re-check before the send click (wave 11):
            // quota/login/verification appearing while the prompt
            // sat in the composer blocks the click; the draft is
            // left in the tab for Ali, nothing is dispatched.
            {
                let fresh = parse_state(&cdp.eval(&state_expr(&map))?)?;
                if let Some((stop, evidence_kind)) = pre_dispatch_gate(site.id, &fresh) {
                    return Err(format!(
                        "{}: {} {evidence_kind} reports a gate before send                          (url={}); prompt left unsent in the composer — {}",
                        stop.code(),
                        site.id,
                        sanitize_url(fresh["url"].as_str().unwrap_or("")),
                        stop.human_action(),
                    ));
                }
            }
            loop {
                if Instant::now() >= fill_deadline {
                    return Err(format!(
                        "BROWSER_MAPPING_STALE: send control not usable after fill \
                         ({last_status}, {} refill(s)); failing closed",
                        guard.refills_used()
                    ));
                }
                let r = parse_state(&cdp.eval(&send_expr(&map))?)?;
                last_status = r.to_string();
                match r["status"].as_str() {
                    Some("OK") => {
                        evidence.send_tier = r["tier"].as_u64();
                        evidence.send_label = r["label"].as_str().map(|s| s.to_string());
                        break 'fill_send;
                    }
                    Some("AMBIGUOUS_SEND") => {
                        // Duplicates may be a hydration transient;
                        // only the deadline makes it a hard failure.
                        std::thread::sleep(Duration::from_millis(750));
                        if Instant::now() >= fill_deadline {
                            return Err(format!(
                                "BROWSER_SEND_AMBIGUOUS: multiple enabled send candidates in tier {}; \
                                 refusing to guess ({r})",
                                r["tier"].as_u64().unwrap_or(0)
                            ));
                        }
                    }
                    _ => {
                        let v =
                            parse_state(&cdp.eval(&verify_composer_expr(&map, prompt))?)?;
                        match guard.on_send_disabled(composer_value(v["status"].as_str())) {
                            drivers::FillAction::WaitForSend => {
                                std::thread::sleep(Duration::from_millis(750));
                            }
                            drivers::FillAction::Refill { force } => {
                                force_next = force;
                                continue 'fill_send;
                            }
                            drivers::FillAction::FailClosed(why) => {
                                return Err(format!(
                                    "BROWSER_MAPPING_STALE: {why} (send={r} composer={v}); \
                                     failing closed"
                                ));
                            }
                            _ => std::thread::sleep(Duration::from_millis(750)),
                        }
                    }
                }
            }
        }

        // Poll the new turn: busy/Stop detach + stable assistant
        // text, via the reviewed completion tracker. A new error
        // marker fails the turn; the dispatched turn is never resent.
        let poll = Duration::from_millis(500);
        let max_polls = (options.reply_timeout.as_millis() / poll.as_millis()).max(1) as u32;
        let mut tracker = CompletionTracker::new(
            drivers::CompletionStrategy::StopDetachPlusStableText,
            6,
            max_polls,
        )?;
        loop {
            std::thread::sleep(poll);
            let state = parse_state(&cdp.eval(&state_expr(&map))?)?;
            evidence.final_url = state["url"].as_str().map(sanitize_url);
            evidence.title = state["title"].as_str().map(|s| s.to_string());
            evidence.assistant_count_after = state["assistantCount"].as_u64().unwrap_or(0);
            evidence.page_snippet = state["bodySnippet"].as_str().map(|s| s.to_string());
            let count = evidence.assistant_count_after;
            let text = if count > baseline_count {
                state["assistantText"].as_str().unwrap_or("")
            } else {
                ""
            };
            let error_text = state["errorText"].as_str().unwrap_or("");
            if let Some(why) = turn_integrity_broken(site.id, baseline_count, &state) {
                return Err(format!(
                    "BROWSER_CONVERSATION_CHANGED: {why}                      (assistantCount {baseline_count}->{count}, url={});                      outcome unknown, turn not resent",
                    evidence.final_url.as_deref().unwrap_or("")
                ));
            }
            // Site refused the chat POST (e.g. Duck.ai 418) and no
            // answer is coming: fail with exact evidence instead of
            // parking on a Stop button until the full timeout. The
            // dispatched turn is never resent.
            if text.is_empty() && count <= baseline_count {
                let net = network_evidence(&cdp.events, site.url);
                if let Some(refusal) = site_refusal(&net, site.url) {
                    return Err(format!(
                        "SITE_REFUSED_HTTP_{}: {} {} refused by the site on this                          browser/network; no assistant answer rendered                          (assistantCount {baseline_count}->{count}, url={})",
                        refusal.status,
                        refusal.method,
                        refusal.url,
                        evidence.final_url.as_deref().unwrap_or("")
                    ));
                }
            }
            // Reviewed error element naming a gate (quota / login /
            // verification): hard stop with the exact code, pending
            // turn never resent, no account/site switch.
            if !error_text.is_empty() && error_text != baseline_error {
                if let Some(stop) = drivers::classify_site_stop_error_text(error_text) {
                    return Err(format!(
                        "{}: {} error element reports a gate ({error_text:?}, \
                         assistantCount {baseline_count}->{count}, url={}); {}",
                        stop.code(),
                        site.id,
                        evidence.final_url.as_deref().unwrap_or(""),
                        stop.human_action(),
                    ));
                }
            }
            // Structural banner gate appearing mid-turn (e.g. Gemma
            // guest quota, which has no reviewed error selector):
            // hard stop, pending turn never resent.
            if let Some((stop, evidence_kind)) = gate_stop_from_state(site.id, &state) {
                return Err(format!(
                    "{}: {} {evidence_kind} reports a gate mid-turn                      (assistantCount {baseline_count}->{count}, url={}); {}",
                    stop.code(),
                    site.id,
                    evidence.final_url.as_deref().unwrap_or(""),
                    stop.human_action(),
                ));
            }
            // A reply beyond the state-read bound is never
            // truncated into a "complete" answer (wave 16):
            // completion of the full text cannot be proven, the
            // outcome is unknown, and the turn is not resent.
            if count > baseline_count
                && state["assistantTextTruncated"].as_bool() == Some(true)
            {
                return Err(format!(
                    "BROWSER_ANSWER_TOO_LARGE: assistant reply exceeds the \
                     262144-char state bound (assistantCount {baseline_count}->{count}, \
                     url={}); outcome unknown, turn not resent",
                    evidence.final_url.as_deref().unwrap_or("")
                ));
            }
            let phase = tracker.observe(Observation {
                assistant_text: text,
                busy_visible: state["busyVisible"].as_u64().unwrap_or(0) > 0,
                done_marker: false,
                error_visible: !error_text.is_empty() && error_text != baseline_error,
            });
            match phase {
                TurnPhase::Done => return Ok(tracker.latest_text().to_string()),
                TurnPhase::Failed(reason) => {
                    return Err(format!(
                        "WEBSITE_CHAT_FAILED: {reason:?} errorText={error_text:?} \
                         assistantCount {baseline_count}->{count} url={}",
                        evidence.final_url.as_deref().unwrap_or("")
                    ));
                }
                TurnPhase::TimedOut => {
                    let partial = tracker.latest_text();
                    return Err(format!(
                        "WEBSITE_CHAT_TIMEOUT: no proven completion within {:?} \
                         (assistantCount {baseline_count}->{count}, partial={partial:?}, \
                         errorText={error_text:?}, url={})",
                        options.reply_timeout,
                        evidence.final_url.as_deref().unwrap_or("")
                    ));
                }
                _ => {}
            }
        }
    };

    let result = run(&mut cdp, &mut evidence);
    evidence.network = network_evidence(&cdp.events, site.url);
    match &result {
        Ok(reply) => evidence.reply = Some(reply.clone()),
        Err(e) => {
            // Attach exact network evidence (e.g. Duck.ai HTTP 418
            // chat refusal) to the failure instead of guessing.
            let refused: Vec<String> = evidence
                .network
                .iter()
                .filter(|n| n.status >= 400 || n.status == 0)
                .map(|n| format!("{} {} -> {}", n.method, n.url, n.status))
                .collect();
            evidence.error = Some(if refused.is_empty() {
                e.clone()
            } else {
                format!("{e} | network: {}", refused.join("; "))
            });
        }
    }
    evidence.elapsed_ms = started.elapsed().as_millis();

    if let Some(dir) = &options.evidence_dir {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let stem = format!("{}-{stamp}", site.id);
        if std::fs::create_dir_all(dir).is_ok() {
            // Screenshot (best effort; failure never masks the result).
            if let Ok(shot) = cdp.call(
                "Page.captureScreenshot",
                serde_json::json!({"format": "png", "captureBeyondViewport": false}),
            ) {
                if let Some(data) = shot["data"].as_str() {
                    if let Ok(bytes) = cdp_wire::base64_decode(data) {
                        let path = dir.join(format!("{stem}.png"));
                        if std::fs::write(&path, bytes).is_ok() {
                            evidence.screenshot_path = Some(path.display().to_string());
                        }
                    }
                }
            }
            let path = dir.join(format!("{stem}.json"));
            evidence.evidence_path = Some(path.display().to_string());
            if let Ok(json) = serde_json::to_string_pretty(&evidence) {
                let _ = std::fs::write(&path, json);
            }
        }
    }

    match result {
        Ok(_) => Ok(evidence),
        Err(_) => Err(evidence.error.clone().unwrap_or_else(|| "website chat failed".into())),
    }
}

/// Chat through a website model. Fail-closed unless the site is a
/// mapped guest site (builtin reviewed map, or a reviewed map
/// supplied by the caller) AND a browser is reachable.
pub fn website_chat(site_id: &str, prompt: &str, map: Option<&SelectorMap>, debug_port: u16)
    -> Result<String, String>
{
    let options = ChatOptions { debug_port, ..Default::default() };
    website_chat_evidence(site_id, prompt, map, &options)
        .map(|ev| ev.reply.unwrap_or_default())
}

// ---------------------------------------------------------------------
// Gateway-compatible website agent loop (wave 5, lane E)
// ---------------------------------------------------------------------
//
// A website model exposed through the gateway's own wire shapes:
// OpenAI Chat Completions and Anthropic Messages bodies in, the same
// shapes out (including `tool_calls` / `tool_use`, finish/stop
// reasons, structured errors and buffered SSE when `stream: true`),
// mirroring `unified_gateway::Gateway::handle` / `GatewayResponse`.
// This crate deliberately has no core/gateway dependency (its
// Cargo.toml is outside this lane), so the interface is JSON-value
// based and the two seams below are traits the unified/gateway lane
// adapts:
//
// * [`WebsiteTransport`] — one turn on the site's ONE persistent tab
//   in the ONE browser ([`CdpWebsiteTransport`]); fixture transports
//   prove the loop offline.
// * [`WebsiteMonitorSink`] — monitor events whose fields map 1:1
//   onto core's bug monitor (see [`WebsiteMonitorEvent`]).
//
// Exactly-once: a tool call is marked dispatched the moment it is
// handed to the gateway client, its result is recorded once, a
// duplicate result / a new user turn while a result is pending / a
// tool-set change mid-conversation all refuse with 409 and zero
// transport contact. Follow-up continuity: repair and tool-result
// prompts go to the same tab/conversation; instructions are sent
// once, later user turns are sent as-is (client-resent history is
// not replayed into the tab). Login-gated and unmapped sites fail
// closed before any transport contact; quota/login/verification
// stops are hard stops (no resend, no account/site switch, no
// CAPTCHA bypass, no fake accounts) until an explicit
// `metadata.resume: true` request in the same conversation.

/// One monitor event, field-for-field mappable onto core's bug
/// monitor. The adapter in the unified/gateway lane is:
///
/// ```text
/// bugs.point(Section::Website, Some(&ev.site),
///     EventKind::parse(ev.kind).unwrap_or(EventKind::Error),
///     &ev.operation, Outcome::parse(ev.outcome) /* or match */,
///     ev.cause_code.as_deref().map(Cause::new))
/// ```
///
/// API gaps noted (core not edited in this lane): this crate has no
/// `unified-core` dependency, so events are emitted through the sink
/// trait instead of calling `BugMonitor` directly; core's
/// `EventKind` has no quota/rate-limit kind (those stops use kind
/// `error` + cause code, which core's classifier groups as
/// `rate-limited`); and `BugMonitor::point` cannot carry
/// model/correlation/metrics — use `record_event(BugEvent::…)` with
/// `.model(..)`, `.correlation(..)`, `.detail_int(..)` to keep them.
/// Events never carry prompt/reply/tool-argument/result text, only
/// lengths, counts, ids and stable codes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebsiteMonitorEvent {
    /// Always `"website"` (core `Section::Website`).
    pub section: &'static str,
    /// Core `EventKind` string: dispatch | reply | tool | login |
    /// verification | error.
    pub kind: &'static str,
    pub operation: String,
    /// Core `Outcome` string: ok | refused | failed | observed.
    pub outcome: &'static str,
    pub cause_code: Option<String>,
    pub site: String,
    pub model: Option<String>,
    /// Clean human display name (`"Gemma AI model"`), never an
    /// internal code (wave 9).
    pub display_model: Option<String>,
    /// Fine-grained single-monitor category: quota | rate-limited
    /// | verification | login | selector-drift | stale-tab |
    /// outcome-unknown | exactly-once | dispatch | reply | tool |
    /// site-error (wave 9; `kind` stays core-vocabulary).
    pub category: &'static str,
    /// Conversation id, or tool call id for tool events.
    pub correlation_id: Option<String>,
    /// Integer metrics only (lengths/counts/turn), never text.
    pub metrics: Vec<(&'static str, i64)>,
}

/// Sink for [`WebsiteMonitorEvent`]s (core bug-monitor adapter in
/// production, a `Vec` in tests).
pub trait WebsiteMonitorSink {
    fn record(&mut self, event: &WebsiteMonitorEvent);
}

/// Discard monitor events (explicit opt-out at the call site).
pub struct NullMonitorSink;
impl WebsiteMonitorSink for NullMonitorSink {
    fn record(&mut self, _event: &WebsiteMonitorEvent) {}
}
impl WebsiteMonitorSink for Vec<WebsiteMonitorEvent> {
    fn record(&mut self, event: &WebsiteMonitorEvent) {
        self.push(event.clone());
    }
}
impl<F: FnMut(&WebsiteMonitorEvent)> WebsiteMonitorSink for F {
    fn record(&mut self, event: &WebsiteMonitorEvent) {
        self(event);
    }
}

/// Single-monitor taxonomy for a website failure code (wave 9):
/// `(core EventKind, fine-grained category)`. Every quota / login /
/// verification / drift / stale-tab / outcome-unknown failure in
/// this crate classifies through here into the one bugs monitor —
/// there is no per-site or per-path monitor.
pub fn classify_website_failure(code: &str) -> (&'static str, &'static str) {
    if let Some(stop) = drivers::classify_site_stop_code(code) {
        return (stop.monitor_kind(), stop.monitor_category());
    }
    let upper = code.to_ascii_uppercase();
    let tokens: Vec<&str> = upper.split('_').filter(|t| !t.is_empty()).collect();
    let has = |w: &str| tokens.iter().any(|t| *t == w);
    if upper.contains("SELECTOR_MAP_DRIFT") || has("MAPPING") {
        ("error", "selector-drift")
    } else if upper.contains("TAB_STALE") || upper.contains("TAB_RECOVERY") {
        ("error", "stale-tab")
    } else if has("TIMEOUT") || upper.contains("OUTCOME_UNKNOWN") {
        ("error", "outcome-unknown")
    } else if upper.contains("EXACTLY_ONCE") || upper.contains("RESULT_PENDING") {
        ("tool", "exactly-once")
    } else if has("TOOL") {
        ("tool", "tool")
    } else {
        ("error", "site-error")
    }
}

/// Whether a failed turn provably reached the site (wave 9).
/// Exactly-once under retry/timeout hinges on this: only
/// `NotDispatched` may be retried automatically; `Dispatched` and
/// `Unknown` block the conversation until a human-confirmed resume,
/// because resending could duplicate the turn in the tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DispatchCertainty {
    NotDispatched,
    Dispatched,
    Unknown,
}

impl DispatchCertainty {
    pub fn from_code(code: &str) -> Self {
        let upper = code.to_ascii_uppercase();
        const NOT_DISPATCHED: &[&str] = &[
            "BROWSER_UNAVAILABLE",
            "BROWSER_TAB_STALE",
            "BROWSER_MAPPING_REQUIRED",
            "BROWSER_MAPPING_STALE",
            "BROWSER_MAPPING_AMBIGUOUS",
            "BROWSER_PREFLIGHT",
            "BROWSER_PREFLIGHT_COMPOSER_NOT_EMPTY",
            "INVALID_SELECTOR",
            "BROWSER_SEND_AMBIGUOUS",
            "SELECTOR_MAP_DRIFT",
            "BROWSER_OFF_SITE_TAB",
            "LOGIN_GATED",
            "UNKNOWN_SITE",
        ];
        // Exact codes only: a lookalike such as
        // BROWSER_UNAVAILABLE_AFTER_SEND must not inherit the
        // provably-not-dispatched verdict of BROWSER_UNAVAILABLE.
        if NOT_DISPATCHED.iter().any(|c| upper == *c)
            || upper == "LOGIN_GATED_MANUAL_SIGNIN_REQUIRED"
        {
            DispatchCertainty::NotDispatched
        } else if upper.starts_with("SITE_REFUSED")
            || upper == "WEBSITE_CHAT_FAILED"
            || upper == "BROWSER_SITE_ERROR"
        {
            DispatchCertainty::Dispatched
        } else {
            // Timeout and anything unrecognised: the turn may be in
            // the tab. Unknown is never treated as safe to resend.
            DispatchCertainty::Unknown
        }
    }
}

/// A failed website turn. `stop` is set for quota/login/verification
/// gates: the loop hard-stops and nothing is resent.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WebsiteTurnError {
    pub code: String,
    pub message: String,
    pub stop: Option<AgentSiteStop>,
    pub http_status: u16,
    pub certainty: DispatchCertainty,
}

impl WebsiteTurnError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        let code = code.into();
        let stop = drivers::classify_site_stop_code(&code);
        let http_status = stop.map(|s| s.gateway_status()).unwrap_or(502);
        let certainty = DispatchCertainty::from_code(&code);
        Self { code, message: message.into(), stop, http_status, certainty }
    }

    pub fn with_certainty(mut self, certainty: DispatchCertainty) -> Self {
        self.certainty = certainty;
        self
    }

    /// Automatic retry is safe only when nothing was dispatched
    /// and no site gate is in force.
    pub fn retry_safe(&self) -> bool {
        self.certainty == DispatchCertainty::NotDispatched && self.stop.is_none()
    }

    /// Build from this crate's `CODE: detail` error strings.
    pub fn from_message(message: String) -> Self {
        let code = message
            .split(':')
            .next()
            .filter(|c| {
                !c.is_empty()
                    && c.chars().all(|ch| ch.is_ascii_uppercase() || ch == '_' || ch.is_ascii_digit())
            })
            .unwrap_or("WEBSITE_CHAT_FAILED")
            .to_string();
        Self::new(code, message)
    }
}

impl std::fmt::Display for WebsiteTurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}
impl std::error::Error for WebsiteTurnError {}

/// One prompt turn on a site's persistent tab/conversation,
/// returning the proven-complete reply text. Implementations must
/// never open a second browser, never automate sign-in, and never
/// resend a dispatched turn.
pub trait WebsiteTransport {
    fn send_turn(
        &mut self,
        site: &str,
        conversation_id: &str,
        prompt: &str,
    ) -> Result<String, WebsiteTurnError>;
}

/// Real transport: the site's one persistent tab in the one already
/// running browser (CDP `debug_port` from [`ChatOptions`]). It never
/// launches a browser — starting/reusing the single browser is
/// `one_browser::OneBrowser::ensure_browser`'s job in the unified
/// binary — and never navigates an existing tab: a remembered tab
/// that is off-site (e.g. on a sign-in host) is a login hard stop,
/// not something to navigate away from. A tab is created only when
/// the site has none in this browser.
pub struct CdpWebsiteTransport {
    pub options: ChatOptions,
    known_tabs: HashMap<String, String>,
}

impl CdpWebsiteTransport {
    pub fn new(options: ChatOptions) -> Self {
        Self { options, known_tabs: HashMap::new() }
    }
    pub fn known_tab(&self, site: &str) -> Option<&str> {
        self.known_tabs.get(site).map(|s| s.as_str())
    }
    pub fn remember_tab(&mut self, site: &str, target_id: &str) {
        self.known_tabs.insert(site.to_string(), target_id.to_string());
    }
}

/// Pure stale-tab retry decision (wave 9): one recovery attempt,
/// only for a provably-not-dispatched stale-tab failure, and only
/// when re-planning found a different tab/websocket than the one
/// that just failed. A dispatched/unknown turn is never retried.
pub fn stale_tab_retry_allowed(
    attempt: u32,
    error: &WebsiteTurnError,
    failed_tab_key: &str,
    next_tab_key: &str,
) -> bool {
    attempt == 0
        && error.code == "BROWSER_TAB_STALE"
        && error.certainty == DispatchCertainty::NotDispatched
        && error.stop.is_none()
        && failed_tab_key != next_tab_key
}

impl WebsiteTransport for CdpWebsiteTransport {
    fn send_turn(
        &mut self,
        site: &str,
        _conversation_id: &str,
        prompt: &str,
    ) -> Result<String, WebsiteTurnError> {
        // Fail closed (login-gated / unmapped) before any browser contact.
        drivers::dispatch_gate(site, false)
            .map_err(|r| WebsiteTurnError::new(r.code, r.to_string()))?;
        let port = self.options.debug_port;
        // At most two attempts: the second only recovers a stale
        // tab (closed/recreated/undrivable) inside the SAME browser
        // after a provably-not-dispatched failure. Never a second
        // browser, never a resend of a dispatched turn.
        let mut failed_tab_key: Option<String> = None;
        let mut last_stale: Option<WebsiteTurnError> = None;
        for attempt in 0..2u32 {
            let tabs = one_browser::list_tabs(port).map_err(|e| {
                WebsiteTurnError::new(
                    "BROWSER_UNAVAILABLE",
                    format!(
                        "BROWSER_UNAVAILABLE: no running browser on CDP port {port} ({e}); \
                         the one browser is started by the unified binary, never a second one here"
                    ),
                )
            })?;
            let detail = one_browser::plan_tab_detailed(
                &tabs,
                site,
                self.known_tabs.get(site).map(|s| s.as_str()),
            )
            .map_err(WebsiteTurnError::from_message)?;
            let tab = match detail.plan {
                one_browser::TabPlan::Reuse(tab) => {
                    self.remember_tab(site, &tab.id);
                    if !one_browser::tab_matches_site(&tab.url, site) {
                        return Err(WebsiteTurnError::new(
                            "BROWSER_LOGIN_REQUIRED",
                            format!(
                                "BROWSER_LOGIN_REQUIRED: the remembered {site} tab is off-site \
                                 ({}), likely a sign-in page; it is left exactly as-is for Ali \
                                 to sign in manually in that same tab",
                                one_browser::sanitize_url(&tab.url)
                            ),
                        ));
                    }
                    tab
                }
                one_browser::TabPlan::Create { url, .. } => {
                    let tab = one_browser::create_tab(port, &url)
                        .map_err(WebsiteTurnError::from_message)?;
                    self.remember_tab(site, &tab.id);
                    tab
                }
            };
            let tab_key = format!(
                "{}|{}",
                tab.id,
                tab.web_socket_debugger_url.as_deref().unwrap_or("")
            );
            if let (Some(failed), Some(err)) = (&failed_tab_key, &last_stale) {
                if !stale_tab_retry_allowed(attempt - 1, err, failed, &tab_key) {
                    return Err(err.clone());
                }
            }
            let Some(ws_url) = tab.web_socket_debugger_url.clone() else {
                // Undrivable target: stale, nothing dispatched.
                // Re-plan once in the same browser (another live
                // site tab may be drivable); never create a
                // duplicate while this tab exists.
                let err = WebsiteTurnError::new(
                    "BROWSER_TAB_STALE",
                    format!(
                        "BROWSER_TAB_STALE: {site} tab has no CDP websocket URL; \
                         nothing was dispatched"
                    ),
                );
                if attempt == 0 {
                    failed_tab_key = Some(tab_key);
                    last_stale = Some(err);
                    continue;
                }
                return Err(err);
            };
            // Same tab, no navigation: the conversation continues.
            match website_chat_on_tab(site, prompt, None, &self.options, &ws_url, false) {
                Ok(evidence) => {
                    return evidence.reply.ok_or_else(|| {
                        WebsiteTurnError::new(
                            "WEBSITE_CHAT_FAILED",
                            evidence
                                .error
                                .unwrap_or_else(|| "website chat produced no reply".into()),
                        )
                    });
                }
                Err(message) => {
                    let err = WebsiteTurnError::from_message(message);
                    if attempt == 0
                        && err.code == "BROWSER_TAB_STALE"
                        && err.certainty == DispatchCertainty::NotDispatched
                    {
                        failed_tab_key = Some(tab_key);
                        last_stale = Some(err);
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        Err(last_stale.unwrap_or_else(|| {
            WebsiteTurnError::new(
                "BROWSER_TAB_STALE",
                "BROWSER_TAB_STALE: tab recovery exhausted in the same browser; \
                 nothing was dispatched",
            )
        }))
    }
}

/// Gateway model id for a website site, e.g. `website:gemma`.
pub fn website_gateway_model_id(site: &str) -> String {
    format!("website:{site}")
}

/// Resolve a gateway model id to a site id. Accepts
/// `website:<site>` (advertised form) and the bare site id.
pub fn parse_website_gateway_model(model: &str) -> Option<&'static str> {
    let candidate = model.strip_prefix("website:").unwrap_or(model);
    sites().into_iter().find(|s| s.id == candidate).map(|s| s.id)
}

/// OpenAI-shaped model list (`GET /v1/models` body) advertising only
/// the dispatchable mapped guest sites. Login-gated/unmapped sites
/// are never advertised as routable models; see
/// [`website_gateway_catalog`] for the full honest picture.
/// `live_verified` stays false until a live guest turn is proven in
/// the real host — a reviewed map is not live acceptance.
pub fn website_gateway_models() -> serde_json::Value {
    let data: Vec<serde_json::Value> = sites()
        .into_iter()
        .filter(|s| drivers::dispatch_gate(s.id, false).is_ok())
        .map(|s| {
            serde_json::json!({
                "id": website_gateway_model_id(s.id),
                "object": "model",
                "owned_by": format!("website-{}", s.id),
                "x_website": {
                    "site": s.id, "url": s.url, "access": "guest",
                    "display_name": model_display::display_name(s.id, None, None),
                    "live_verified": false,
                },
            })
        })
        .collect();
    serde_json::json!({"object": "list", "data": data})
}

/// All eight sites with dispatchability, for status/doctor surfaces.
pub fn website_gateway_catalog() -> serde_json::Value {
    let data: Vec<serde_json::Value> = sites()
        .into_iter()
        .map(|s| {
            let gate = drivers::dispatch_gate(s.id, false);
            serde_json::json!({
                "id": website_gateway_model_id(s.id),
                "site": s.id,
                "url": s.url,
                "mapped": s.mapped,
                "display_name": model_display::display_name(s.id, None, None),
                "dispatchable": gate.is_ok(),
                "fail_closed": gate.as_ref().err().map(|r| serde_json::json!({
                    "code": r.code, "reason": r.reason,
                    "human_action": r.human_action, "not_dispatched": true,
                })),
                "live_verified": false,
                "note": s.note,
            })
        })
        .collect();
    serde_json::json!({"object": "list", "data": data})
}

/// HTTP-shaped gateway response, mirroring
/// `unified_gateway::GatewayResponse` field-for-field so the gateway
/// lane can return it verbatim.
#[derive(Debug, Clone, PartialEq)]
pub struct WebsiteGatewayResponse {
    pub status: u16,
    pub content_type: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl WebsiteGatewayResponse {
    fn json(status: u16, value: &serde_json::Value) -> Self {
        Self {
            status,
            content_type: "application/json".into(),
            headers: Vec::new(),
            body: value.to_string(),
        }
    }
    pub fn json_value(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| serde_json::json!({}))
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone)]
struct GatewayFail {
    status: u16,
    code: String,
    message: String,
    param: Option<String>,
    stop: Option<AgentSiteStop>,
}

impl GatewayFail {
    fn invalid(param: &str, message: impl Into<String>) -> Self {
        Self {
            status: 400,
            code: "invalid_request".into(),
            message: message.into(),
            param: Some(param.into()),
            stop: None,
        }
    }
    fn conflict(code: &str, message: impl Into<String>) -> Self {
        Self { status: 409, code: code.into(), message: message.into(), param: None, stop: None }
    }
}

fn render_gateway_error(protocol: &str, fail: &GatewayFail) -> WebsiteGatewayResponse {
    let (error_type, value) = if protocol == "anthropic" {
        let t = match fail.status {
            400 => "invalid_request_error",
            401 => "authentication_error",
            403 => "permission_error",
            404 => "not_found_error",
            409 => "invalid_request_error",
            429 => "rate_limit_error",
            _ => "api_error",
        };
        (
            t,
            serde_json::json!({"type": "error", "error": {
                "type": t, "message": fail.message, "code": fail.code,
            }}),
        )
    } else {
        let t = match fail.status {
            400 | 404 | 409 => "invalid_request_error",
            401 => "authentication_error",
            403 => "permission_error",
            429 => "rate_limit_error",
            _ => "api_error",
        };
        (
            t,
            serde_json::json!({"error": {
                "message": fail.message, "type": t,
                "param": fail.param, "code": fail.code,
            }}),
        )
    };
    let _ = error_type;
    let mut resp = WebsiteGatewayResponse::json(fail.status, &value);
    if fail.status == 429 {
        resp.headers.push(("Retry-After".into(), "60".into()));
    }
    if let Some(stop) = fail.stop {
        resp.headers.push(("x-website-stop".into(), stop.code().to_string()));
    }
    resp
}

#[derive(Debug, Clone, Default)]
struct NormMsg {
    role: String,
    text: String,
    tool_call_id: Option<String>,
    is_error: bool,
}

#[derive(Debug, Clone)]
struct ParsedGatewayRequest {
    model: String,
    site: Option<&'static str>,
    system: Option<String>,
    messages: Vec<NormMsg>,
    tools: Vec<AgentToolDef>,
    tool_schemas: serde_json::Value,
    required: bool,
    forced: Option<String>,
    tools_disabled: bool,
    stream: bool,
    conversation_id: Option<String>,
    resume: bool,
}

fn content_text(content: &serde_json::Value) -> String {
    content_text_depth(content, 0)
}

fn content_text_depth(content: &serde_json::Value, depth: u32) -> String {
    // Programmatically built values can nest deeper than the
    // JSON parser's own limit; recursion is bounded (wave 16).
    if depth > 8 {
        return String::new();
    }
    match content {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter_map(|p| {
                p["text"].as_str().map(|s| s.to_string()).or_else(|| {
                    if p["type"] == "tool_result" {
                        Some(content_text_depth(&p["content"], depth + 1))
                    } else if p["type"] == "tool_use" {
                        // History continuity: a past call is context
                        // only, never re-dispatched from here.
                        Some(format!(
                            "[tool call {} id={} arguments={}]",
                            p["name"].as_str().unwrap_or("?"),
                            p["id"].as_str().unwrap_or("?"),
                            p["input"]
                        ))
                    } else {
                        None
                    }
                })
            })
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn field_type(schema: &serde_json::Value) -> drivers::AgentFieldType {
    use drivers::AgentFieldType as T;
    match schema["type"].as_str() {
        Some("string") => T::String,
        Some("number") => T::Number,
        Some("integer") => T::Integer,
        Some("boolean") => T::Boolean,
        Some("object") => T::Object,
        Some("array") => T::Array,
        Some("null") => T::Null,
        _ => T::Any,
    }
}

/// JSON-Schema tool definition -> loop tool policy. The full schema
/// is also shown to the model in the first prompt (the loop's own
/// instructions list name + required fields only); the loop
/// validates name/required/declared-field types shallowly and the
/// host still validates fully before executing.
fn agent_tool_def(name: &str, schema: &serde_json::Value) -> AgentToolDef {
    let required: Vec<String> = schema["required"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    let fields: Vec<drivers::AgentField> = schema["properties"]
        .as_object()
        .map(|props| {
            props
                .iter()
                .map(|(k, v)| drivers::AgentField::new(k.clone(), field_type(v)))
                .collect()
        })
        .unwrap_or_default();
    let def = AgentToolDef::new(
        name,
        &required.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        fields,
    );
    // JSON Schema allows additional properties unless explicitly closed.
    if schema["additionalProperties"] == serde_json::json!(false) {
        def
    } else {
        def.open()
    }
}

fn parse_gateway_request(
    protocol: &str,
    body: &serde_json::Value,
) -> Result<ParsedGatewayRequest, GatewayFail> {
    let model = body["model"]
        .as_str()
        .filter(|m| !m.trim().is_empty())
        .ok_or_else(|| GatewayFail::invalid("model", "model is required"))?
        .to_string();
    let site = parse_website_gateway_model(&model);
    let anthropic = protocol == "anthropic";
    let mut system: Option<String> = None;
    let mut messages: Vec<NormMsg> = Vec::new();
    let raw_messages = body["messages"]
        .as_array()
        .ok_or_else(|| GatewayFail::invalid("messages", "messages must be an array"))?;
    // Flood bounds judged BEFORE normalization allocates (wave
    // 16): the post-normalization 1024/1MB checks below cannot
    // protect against a 10M-message or 10M-content-part body.
    if raw_messages.len() > 1024 {
        return Err(GatewayFail::invalid(
            "messages",
            "at most 1024 messages per website request",
        ));
    }
    for m in raw_messages {
        if let Some(parts) = m["content"].as_array() {
            if parts.len() > 256 {
                return Err(GatewayFail::invalid(
                    "messages",
                    "at most 256 content parts per message",
                ));
            }
        }
        if m["role"].as_str().is_some_and(|r| r.len() > 32 || r.chars().any(|c| c.is_control()))
        {
            return Err(GatewayFail::invalid("messages", "message role is malformed"));
        }
        for id_field in ["tool_call_id", "name"] {
            if m[id_field]
                .as_str()
                .is_some_and(|v| v.len() > 256 || v.chars().any(|c| c.is_control()))
            {
                return Err(GatewayFail::invalid(
                    "messages",
                    "tool call identity is malformed",
                ));
            }
        }
    }
    if anthropic {
        system = match &body["system"] {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Array(_) => Some(content_text(&body["system"])),
            _ => None,
        };
        for m in raw_messages {
            let role = m["role"].as_str().unwrap_or("user").to_string();
            // Anthropic tool results ride in a user turn as blocks.
            let mut pushed_result = false;
            if let Some(blocks) = m["content"].as_array() {
                for b in blocks {
                    if b["type"] == "tool_result" {
                        messages.push(NormMsg {
                            role: "tool".into(),
                            text: content_text(&b["content"]),
                            tool_call_id: b["tool_use_id"].as_str().map(|s| s.to_string()),
                            is_error: b["is_error"].as_bool().unwrap_or(false),
                        });
                        pushed_result = true;
                    }
                }
            }
            if pushed_result {
                // Text riding with the result ("also check X") is a
                // real instruction: keep it as the next user turn
                // instead of silently dropping it.
                let text: Vec<String> = m["content"]
                    .as_array()
                    .map(|blocks| {
                        blocks
                            .iter()
                            .filter(|b| b["type"] == "text")
                            .filter_map(|b| b["text"].as_str().map(|t| t.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                let text = text.join("");
                if !text.trim().is_empty() {
                    messages.push(NormMsg {
                        role: "user".into(),
                        text,
                        ..Default::default()
                    });
                }
            } else {
                messages.push(NormMsg {
                    role,
                    text: content_text(&m["content"]),
                    ..Default::default()
                });
            }
        }
    } else {
        let mut system_parts: Vec<String> = Vec::new();
        for m in raw_messages {
            let role = m["role"].as_str().unwrap_or("user").to_string();
            match role.as_str() {
                "system" | "developer" => system_parts.push(content_text(&m["content"])),
                "tool" | "function" => messages.push(NormMsg {
                    role: "tool".into(),
                    text: content_text(&m["content"]),
                    tool_call_id: m["tool_call_id"]
                        .as_str()
                        .or_else(|| m["name"].as_str())
                        .map(|s| s.to_string()),
                    is_error: m["is_error"].as_bool().unwrap_or(false),
                }),
                _ => {
                    let mut text = content_text(&m["content"]);
                    if let Some(calls) = m["tool_calls"].as_array() {
                        for c in calls {
                            text.push_str(&format!(
                                "[tool call {} id={} arguments={}]",
                                c["function"]["name"].as_str().unwrap_or("?"),
                                c["id"].as_str().unwrap_or("?"),
                                c["function"]["arguments"]
                                    .as_str()
                                    .unwrap_or("{}")
                            ));
                        }
                    }
                    messages.push(NormMsg {
                        role,
                        text,
                        ..Default::default()
                    });
                }
            }
        }
        if !system_parts.is_empty() {
            system = Some(system_parts.join("\n"));
        }
    }
    if messages.is_empty() {
        return Err(GatewayFail::invalid("messages", "at least one message is required"));
    }
    // Bounded request shape (wave 11): the prompt is typed into a
    // website composer and history is held in session memory, so
    // an unbounded message/tool flood is refused up front with
    // zero transport contact instead of wedging the tab.
    const MAX_GATEWAY_MESSAGES: usize = 1024;
    const MAX_GATEWAY_TEXT_BYTES: usize = 1_000_000;
    if messages.len() > MAX_GATEWAY_MESSAGES {
        return Err(GatewayFail::invalid(
            "messages",
            format!("at most {MAX_GATEWAY_MESSAGES} messages per website request"),
        ));
    }
    let text_bytes: usize = messages.iter().map(|m| m.text.len()).sum::<usize>()
        + system.as_deref().map(|t| t.len()).unwrap_or(0);
    if text_bytes > MAX_GATEWAY_TEXT_BYTES {
        return Err(GatewayFail::invalid(
            "messages",
            "website request text exceeds the 1 MB bound; start a new conversation",
        ));
    }

    let mut tools: Vec<AgentToolDef> = Vec::new();
    let mut schemas: Vec<serde_json::Value> = Vec::new();
    if let Some(raw_tools) = body["tools"].as_array() {
        if raw_tools.len() > drivers::MAX_AGENT_TOOLS {
            return Err(GatewayFail::invalid(
                "tools",
                format!("at most {} tools per website request", drivers::MAX_AGENT_TOOLS),
            ));
        }
        let mut schema_bytes = 0usize;
        for (i, t) in raw_tools.iter().enumerate() {
            let (name, schema, description) = if anthropic {
                (t["name"].as_str(), &t["input_schema"], t["description"].as_str())
            } else {
                let f = if t["function"].is_object() { &t["function"] } else { t };
                (f["name"].as_str(), &f["parameters"], f["description"].as_str())
            };
            let name = name.filter(|n| !n.trim().is_empty()).ok_or_else(|| {
                GatewayFail::invalid(&format!("tools[{i}].name"), "tool name is required")
            })?;
            // Duplicate tool names make dispatch ambiguous
            // (exactly-once); schema/description floods are
            // refused before they reach the prompt or the
            // retained request fingerprint (wave 16).
            if tools.iter().any(|t| t.name == name) {
                return Err(GatewayFail::invalid(
                    "tools",
                    format!("duplicate tool name {name:?}"),
                ));
            }
            schema_bytes += schema.to_string().len()
                + description.map(|d| d.len()).unwrap_or(0);
            if schema_bytes > 256 * 1024
                || description.is_some_and(|d| d.len() > 8192)
            {
                return Err(GatewayFail::invalid(
                    "tools",
                    "tool schemas exceed the 256 KB bound",
                ));
            }
            tools.push(agent_tool_def(name, schema));
            schemas.push(serde_json::json!({
                "name": name,
                "description": description.unwrap_or_default(),
                "parameters": schema,
            }));
        }
    }

    let (mut required, mut forced, mut tools_disabled) = (false, None, false);
    let choice = &body["tool_choice"];
    if anthropic {
        match choice["type"].as_str() {
            Some("any") => required = true,
            Some("none") => tools_disabled = true,
            Some("tool") => {
                required = true;
                forced = choice["name"].as_str().map(|s| s.to_string());
            }
            _ => {}
        }
    } else {
        match choice {
            serde_json::Value::String(s) if s == "required" => required = true,
            serde_json::Value::String(s) if s == "none" => tools_disabled = true,
            serde_json::Value::Object(_) => {
                if let Some(name) = choice["function"]["name"]
                    .as_str()
                    .or_else(|| choice["name"].as_str())
                {
                    required = true;
                    forced = Some(name.to_string());
                }
            }
            _ => {}
        }
    }
    if let Some(name) = &forced {
        if !tools.iter().any(|t| &t.name == name) {
            return Err(GatewayFail::invalid(
                "tool_choice",
                format!("tool_choice names unknown tool {name:?}"),
            ));
        }
    }

    let explicit_id = body["metadata"]["conversation_id"]
        .as_str()
        .or_else(|| body["metadata"]["conversationId"].as_str());
    if let Some(id) = explicit_id {
        if id.trim().is_empty()
            || id.len() > 128
            || id.chars().any(|c| c.is_control())
        {
            return Err(GatewayFail::invalid(
                "metadata.conversation_id",
                "conversation_id must be a non-empty id of at most 128 chars",
            ));
        }
    }
    let conversation_id = explicit_id
        .or_else(|| body["user"].as_str())
        .filter(|s| {
            !s.trim().is_empty() && s.len() <= 128 && !s.chars().any(|c| c.is_control())
        })
        .map(|s| s.to_string());
    Ok(ParsedGatewayRequest {
        model,
        site,
        system,
        messages,
        tools,
        tool_schemas: serde_json::Value::Array(schemas),
        required,
        forced,
        tools_disabled,
        stream: body["stream"].as_bool().unwrap_or(false),
        conversation_id,
        resume: body["metadata"]["resume"].as_bool().unwrap_or(false),
    })
}

fn fnv1a_hex(data: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in data.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn estimate_tokens(text: &str) -> u64 {
    (text.chars().count() as u64).div_ceil(4).max(1)
}

#[derive(Clone)]
struct GatewayOutcome {
    text: String,
    call: Option<drivers::AgentToolCall>,
    prompt_chars: usize,
}

/// A turn whose outcome is blocked: a site stop, or a dispatched/
/// unknown-outcome failure (timeout). The exact prompt is kept in
/// memory only so a human-confirmed resume can re-drive that one
/// turn — crucially for tool-result follow-ups, whose result is
/// already recorded exactly once and must never be re-recorded.
/// Nothing here is persisted or sent to the monitor.
struct BlockedTurn {
    fingerprint: String,
    prompt: String,
    tools_disabled: bool,
    stop: Option<AgentSiteStop>,
    code: String,
}

/// Idempotency fingerprint of one gateway request: model, system,
/// normalized messages and tool policy. `stream` and `resume` are
/// excluded — a retry that only flips those is the same request.
/// Full tool-policy identity (name, required, field types,
/// closed/open): a same-name schema change is a different policy.
fn tool_policy_key(tools: &[AgentToolDef]) -> String {
    tools
        .iter()
        .map(|t| {
            let fields: Vec<String> = t
                .fields
                .iter()
                .map(|f| format!("{}:{:?}", f.name, f.field_type))
                .collect();
            format!(
                "{}({})[{}]closed={}",
                t.name,
                t.required_fields.join(","),
                fields.join(","),
                t.closed
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Canonical request identity for idempotent replay / blocked-turn
/// matching. The full length-prefixed canonical form is compared,
/// not a 64-bit hash (wave 11): a crafted FNV collision must not
/// replay another request's outcome or resume the wrong turn.
/// Callers bound how much of it they retain (see replay cache).
fn request_fingerprint(req: &ParsedGatewayRequest) -> String {
    let mut parts: Vec<String> = vec![
        req.model.clone(),
        req.system.clone().unwrap_or_default(),
        format!("required={} forced={:?} disabled={}", req.required, req.forced, req.tools_disabled),
        tool_policy_key(&req.tools),
        // The full schemas are shown to the model, so a schema-only
        // change is a different request, never an idempotent replay.
        req.tool_schemas.to_string(),
    ];
    for m in &req.messages {
        parts.push(format!(
            "{}|{:?}|{}|{}",
            m.role,
            m.tool_call_id,
            m.is_error,
            m.text
        ));
    }
    // Length-prefixed parts: message text containing the separator
    // cannot forge a boundary and collide with a different split.
    parts
        .iter()
        .map(|part| format!("{}:{}", part.len(), part))
        .collect::<Vec<_>>()
        .join("\u{1}")
}

/// One website agent conversation behind the gateway interface.
/// Held by the gateway/unified lane keyed by conversation (see
/// [`WebsiteGateway`]); the tab/conversation continuity lives in the
/// transport, the exactly-once tool state lives here.
pub struct WebsiteAgentSession {
    site: String,
    model: String,
    conversation_id: String,
    loop_: Option<AgentToolLoop>,
    tools_key: Option<String>,
    task_seq: u64,
    started: bool,
    task_done: bool,
    stopped: Option<AgentSiteStop>,
    recorded_call_ids: Vec<String>,
    frame_seq: u64,
    /// Bounded idempotent-replay cache (fingerprint -> outcome):
    /// a client retry of an identical request after a lost
    /// response replays the same outcome (same tool call id) with
    /// zero transport contact instead of dispatching twice.
    replay_cache: Vec<(String, GatewayOutcome)>,
    blocked: Option<BlockedTurn>,
}

impl WebsiteAgentSession {
    pub fn new(site: &str, conversation_id: impl Into<String>) -> Self {
        Self {
            site: site.to_string(),
            model: website_gateway_model_id(site),
            conversation_id: conversation_id.into(),
            loop_: None,
            tools_key: None,
            task_seq: 0,
            started: false,
            task_done: false,
            stopped: None,
            recorded_call_ids: Vec::new(),
            frame_seq: 0,
            replay_cache: Vec::new(),
            blocked: None,
        }
    }

    pub fn site(&self) -> &str {
        &self.site
    }
    pub fn conversation_id(&self) -> &str {
        &self.conversation_id
    }
    pub fn pending_call_id(&self) -> Option<&str> {
        self.loop_.as_ref().and_then(|l| l.pending_call_id())
    }
    pub fn stopped(&self) -> Option<AgentSiteStop> {
        self.stopped
    }

    fn emit(
        &self,
        monitor: &mut dyn WebsiteMonitorSink,
        kind: &'static str,
        operation: &str,
        outcome: &'static str,
        cause_code: Option<String>,
        correlation_id: Option<String>,
        metrics: Vec<(&'static str, i64)>,
    ) {
        let category = match &cause_code {
            Some(code) => classify_website_failure(code).1,
            None => match kind {
                "dispatch" => "dispatch",
                "reply" => "reply",
                "tool" => "tool",
                _ => "site-error",
            },
        };
        // Monitor hygiene (wave 16): ids/codes/operations are
        // bounded single-line tokens. No prompt/reply/tool text,
        // no cookies, no secrets ever ride a monitor event, even
        // if a caller hands this layer a hostile id.
        let clean_token = |raw: &str| -> String {
            raw.chars()
                .filter(|c| !c.is_control() && !c.is_whitespace())
                .take(128)
                .collect()
        };
        monitor.record(&WebsiteMonitorEvent {
            section: "website",
            kind,
            operation: clean_token(operation),
            outcome,
            cause_code: cause_code.as_deref().map(clean_token),
            site: self.site.clone(),
            model: Some(self.model.clone()),
            display_model: Some(model_display::display_name(&self.site, None, None)),
            category,
            correlation_id: correlation_id
                .or_else(|| Some(self.conversation_id.clone()))
                .as_deref()
                .map(clean_token),
            metrics,
        });
    }

    /// Per-turn frame code: sequence plus a time hash, so result
    /// content that saw the previous frame cannot predict the next
    /// END line (record_result also refuses a forged boundary).
    fn next_frame_code(&mut self) -> String {
        self.frame_seq += 1;
        // OS entropy (wave 16): the previous FNV-of-conversation
        // + nanosecond hash was predictable to anyone who saw a
        // previous frame and could guess the clock.
        format!(
            "f{}{}",
            self.frame_seq,
            cdp_wire::entropy_hex(12)
        )
    }

    fn ensure_loop(
        &mut self,
        req: &ParsedGatewayRequest,
    ) -> Result<(), GatewayFail> {
        let tools_key = tool_policy_key(&req.tools);
        if let Some(existing) = &self.tools_key {
            if *existing != tools_key && self.started && !self.task_done {
                return Err(GatewayFail::conflict(
                    "BROWSER_TOOL_SCHEMA_INVALID",
                    "tool set changed mid-conversation; start a new conversation \
                     instead of transplanting the agent loop",
                ));
            }
        }
        if self.loop_.is_none() || self.task_done {
            self.task_seq += 1;
            // Per-task loop identity keeps call ids unique across
            // tasks in the same tab conversation.
            let loop_conversation = format!("{}#{}", self.conversation_id, self.task_seq);
            self.loop_ = Some(
                AgentToolLoop::new(
                    &self.site,
                    loop_conversation,
                    req.tools.clone(),
                    req.required && !req.tools_disabled,
                    if req.tools_disabled { None } else { req.forced.as_deref() },
                )
                .map_err(|r| GatewayFail {
                    status: 400,
                    code: r.code.to_string(),
                    message: r.to_string(),
                    param: Some("tools".into()),
                    stop: None,
                })?,
            );
            self.task_done = false;
        }
        self.tools_key = Some(tools_key);
        Ok(())
    }

    /// Send one prompt turn and drive repair turns internally until
    /// the loop yields a dispatch, a final answer, or a stop.
    fn drive(
        &mut self,
        first_prompt: String,
        tools_disabled: bool,
        fingerprint: &str,
        transport: &mut dyn WebsiteTransport,
        monitor: &mut dyn WebsiteMonitorSink,
    ) -> Result<GatewayOutcome, GatewayFail> {
        let mut prompt = first_prompt;
        let mut prompt_chars = 0usize;
        let mut tools_off_refusals = 0u32;
        loop {
            prompt_chars += prompt.chars().count();
            let turn = self.loop_.as_ref().map(|l| l.expected_turn()).unwrap_or(1);
            self.emit(
                monitor,
                "dispatch",
                "website_turn_dispatch",
                "ok",
                None,
                None,
                vec![
                    ("turn", turn as i64),
                    ("prompt_chars", prompt.chars().count() as i64),
                ],
            );
            let reply = match transport.send_turn(&self.site, &self.conversation_id, &prompt) {
                Ok(reply) if reply.len() > 1_000_000 => {
                    // Oversized reply (wave 16): never truncated
                    // into a final answer or a tool call. The
                    // turn was dispatched, so it blocks like an
                    // unknown outcome until human-confirmed resume.
                    self.blocked = Some(BlockedTurn {
                        fingerprint: fingerprint.to_string(),
                        prompt: prompt.clone(),
                        tools_disabled,
                        stop: None,
                        code: "BROWSER_ANSWER_TOO_LARGE".to_string(),
                    });
                    self.emit(
                        monitor,
                        "error",
                        "website_turn_failed",
                        "failed",
                        Some("BROWSER_ANSWER_TOO_LARGE".into()),
                        None,
                        vec![("turn", turn as i64), ("reply_chars", reply.chars().count() as i64)],
                    );
                    return Err(GatewayFail {
                        status: 502,
                        code: "BROWSER_ANSWER_TOO_LARGE".into(),
                        message: "website reply exceeds the 1 MB bound; it was not                                   truncated or executed, and automatic retry is                                   refused (exactly-once)"
                            .into(),
                        param: None,
                        stop: None,
                    });
                }
                Ok(reply) => reply,
                Err(e) => {
                    if let Some(stop) = e.stop {
                        self.stopped = Some(stop);
                        // Keep the exact turn for human-confirmed
                        // resume (tool-result follow-ups included:
                        // their result is already recorded once).
                        self.blocked = Some(BlockedTurn {
                            fingerprint: fingerprint.to_string(),
                            prompt: prompt.clone(),
                            tools_disabled,
                            stop: Some(stop),
                            code: stop.code().to_string(),
                        });
                        if let Some(lp) = self.loop_.as_mut() {
                            lp.observe_site_stop(stop, "");
                        }
                        self.emit(
                            monitor,
                            stop.monitor_kind(),
                            "website_site_stop",
                            "refused",
                            Some(stop.code().to_string()),
                            None,
                            vec![("turn", turn as i64)],
                        );
                        return Err(GatewayFail {
                            status: stop.gateway_status(),
                            code: stop.gateway_error_code().to_string(),
                            message: format!("{} — {}", e.message, stop.human_action()),
                            param: None,
                            stop: Some(stop),
                        });
                    }
                    // Dispatched/unknown outcome (e.g. timeout):
                    // block automatic retry — resending could
                    // duplicate the turn in the tab. Only a
                    // human-confirmed resume re-drives it.
                    // Provably-not-dispatched failures stay
                    // retry-safe and block nothing.
                    if e.certainty != DispatchCertainty::NotDispatched {
                        self.blocked = Some(BlockedTurn {
                            fingerprint: fingerprint.to_string(),
                            prompt: prompt.clone(),
                            tools_disabled,
                            stop: None,
                            code: e.code.clone(),
                        });
                    }
                    self.emit(
                        monitor,
                        "error",
                        "website_turn_failed",
                        "failed",
                        Some(e.code.clone()),
                        None,
                        vec![("turn", turn as i64)],
                    );
                    return Err(GatewayFail {
                        status: e.http_status,
                        code: e.code.clone(),
                        message: if e.retry_safe() {
                            e.message.clone()
                        } else {
                            format!(
                                "{} — outcome in the tab is not proven; automatic                                  retry is refused (exactly-once), inspect the tab                                  then resend with metadata.resume=true",
                                e.message
                            )
                        },
                        param: None,
                        stop: None,
                    });
                }
            };
            self.started = true;
            let action = self
                .loop_
                .as_mut()
                .expect("loop ensured")
                .observe_reply(turn, TurnPhase::Done, &reply);
            let classification = match &action {
                AgentLoopAction::Dispatch { .. } => "tool-call",
                AgentLoopAction::Repair { .. } => "repair",
                AgentLoopAction::Final { .. } => "text",
                AgentLoopAction::Stopped { .. } => "stopped",
                _ => "other",
            };
            self.emit(
                monitor,
                "reply",
                "website_turn_reply",
                "ok",
                None,
                None,
                vec![
                    ("turn", turn as i64),
                    ("reply_chars", reply.chars().count() as i64),
                    (
                        "is_tool_call",
                        i64::from(classification == "tool-call"),
                    ),
                ],
            );
            match action {
                AgentLoopAction::Dispatch { call, step } => {
                    if tools_disabled {
                        // Bounded like repairs: a model that keeps
                        // calling tools on a tools-off turn must not
                        // burn the whole 256-step budget in turns.
                        tools_off_refusals += 1;
                        if tools_off_refusals > drivers::MAX_AGENT_TOOL_REPAIRS {
                            self.task_done = true;
                            return Err(GatewayFail {
                                status: 502,
                                code: "BROWSER_TOOL_CALL_INVALID".into(),
                                message: "model kept requesting tools on a                                           tools-disabled turn; stopped, nothing executed"
                                    .into(),
                                param: None,
                                stop: None,
                            });
                        }
                        // Model called a tool on a tools-off turn:
                        // consume the call exactly once internally
                        // (never executed) and let it answer in text.
                        let frame = self.next_frame_code();
                        let lp = self.loop_.as_mut().expect("loop ensured");
                        lp.mark_dispatched(&call.call_id).map_err(|r| {
                            GatewayFail::conflict(r.code, r.to_string())
                        })?;
                        let follow = lp
                            .record_result(
                                &call.call_id,
                                "tools are disabled for this turn; answer in normal text",
                                true,
                                &frame,
                            )
                            .map_err(|r| GatewayFail::conflict(r.code, r.to_string()))?;
                        self.recorded_call_ids.push(call.call_id.clone());
                        self.emit(
                            monitor,
                            "tool",
                            "website_tool_refused_tools_off",
                            "refused",
                            Some("BROWSER_TOOL_CALL_INVALID".into()),
                            Some(call.call_id.clone()),
                            vec![("step", step as i64)],
                        );
                        if let AgentLoopAction::FollowUp { prompt: next, .. } = follow {
                            prompt = next;
                            continue;
                        }
                        unreachable!("record_result yields FollowUp");
                    }
                    // Exactly-once: mark dispatched as it is handed
                    // to the gateway client for execution.
                    self.loop_
                        .as_mut()
                        .expect("loop ensured")
                        .mark_dispatched(&call.call_id)
                        .map_err(|r| GatewayFail::conflict(r.code, r.to_string()))?;
                    self.emit(
                        monitor,
                        "tool",
                        &format!("website_tool_dispatch:{}", call.name),
                        "ok",
                        None,
                        Some(call.call_id.clone()),
                        vec![
                            ("step", step as i64),
                            ("arguments_chars", call.arguments_json.chars().count() as i64),
                        ],
                    );
                    return Ok(GatewayOutcome {
                        text: String::new(),
                        call: Some(call),
                        prompt_chars,
                    });
                }
                AgentLoopAction::Repair { prompt: next, attempt, repair } => {
                    self.emit(
                        monitor,
                        "tool",
                        "website_tool_repair",
                        "observed",
                        Some(repair.code.to_string()),
                        None,
                        vec![("attempt", attempt as i64)],
                    );
                    prompt = next;
                }
                AgentLoopAction::Final { text, steps } => {
                    self.task_done = true;
                    self.emit(
                        monitor,
                        "reply",
                        "website_final",
                        "ok",
                        None,
                        None,
                        vec![("steps", steps as i64)],
                    );
                    return Ok(GatewayOutcome { text, call: None, prompt_chars });
                }
                AgentLoopAction::Stopped { code, reason, human_action, .. } => {
                    self.task_done = true;
                    self.emit(
                        monitor,
                        "error",
                        "website_loop_stopped",
                        "failed",
                        Some(code.to_string()),
                        None,
                        vec![],
                    );
                    return Err(GatewayFail {
                        status: 502,
                        code: code.to_string(),
                        message: match human_action {
                            Some(action) => format!("{code}: {reason} (human action: {action})"),
                            None => format!("{code}: {reason}"),
                        },
                        param: None,
                        stop: None,
                    });
                }
                other => {
                    return Err(GatewayFail {
                        status: 502,
                        code: "BROWSER_AGENT_LOOP_STATE".into(),
                        message: format!("unexpected agent loop action: {other:?}"),
                        param: None,
                        stop: None,
                    });
                }
            }
        }
    }

    fn first_prompt(&self, req: &ParsedGatewayRequest, last_user: &str) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(system) = &req.system {
            if !system.trim().is_empty() {
                parts.push(system.clone());
            }
        }
        // Prior history (stateless client resuming): context only.
        // Tool calls in history were already executed by the host and
        // are never re-dispatched from here.
        let history: Vec<&NormMsg> = req
            .messages
            .iter()
            .take(req.messages.len().saturating_sub(1))
            .filter(|m| !m.text.trim().is_empty())
            .collect();
        if !history.is_empty() {
            let mut lines = vec![
                "Conversation so far (context only; tool calls shown here were \
                 already executed — do not repeat them):"
                    .to_string(),
            ];
            for m in history {
                lines.push(format!("{}: {}", m.role, m.text));
            }
            parts.push(lines.join("\n"));
        }
        if !req.tools.is_empty() && !req.tools_disabled {
            if let Some(lp) = &self.loop_ {
                parts.push(lp.instructions());
            }
            parts.push(format!(
                "Tool schemas (JSON): {}",
                req.tool_schemas
            ));
        }
        parts.push(last_user.to_string());
        parts.join("\n\n")
    }

    /// Handle one gateway request (`protocol`: `"openai"` |
    /// `"anthropic"`) in this session.
    pub fn handle(
        &mut self,
        protocol: &str,
        body: &serde_json::Value,
        transport: &mut dyn WebsiteTransport,
        monitor: &mut dyn WebsiteMonitorSink,
    ) -> WebsiteGatewayResponse {
        match parse_gateway_request(protocol, body) {
            Ok(req) => self.handle_parsed(protocol, &req, transport, monitor),
            Err(fail) => render_gateway_error(protocol, &fail),
        }
    }

    fn handle_parsed(
        &mut self,
        protocol: &str,
        req: &ParsedGatewayRequest,
        transport: &mut dyn WebsiteTransport,
        monitor: &mut dyn WebsiteMonitorSink,
    ) -> WebsiteGatewayResponse {
        match self.handle_inner(req, transport, monitor) {
            Ok(outcome) => self.render_success(protocol, req, &outcome),
            Err(fail) => {
                let mut resp = render_gateway_error(protocol, &fail);
                resp.headers
                    .push(("x-provider".into(), format!("website-{}", self.site)));
                resp
            }
        }
    }

    fn handle_inner(
        &mut self,
        req: &ParsedGatewayRequest,
        transport: &mut dyn WebsiteTransport,
        monitor: &mut dyn WebsiteMonitorSink,
    ) -> Result<GatewayOutcome, GatewayFail> {
        // Idempotent replay (wave 9): an identical retry after a
        // lost response returns the same outcome — same tool call
        // id, so the host dedupes execution — with zero transport
        // contact. A genuinely new turn differs in fingerprint
        // (clients resend growing history) and dispatches normally.
        let fingerprint = request_fingerprint(req);
        if let Some((_, outcome)) =
            self.replay_cache.iter().find(|(fp, _)| *fp == fingerprint)
        {
            let outcome = outcome.clone();
            // A dispatch whose result was already recorded must
            // never replay (wave 11): the lost-response retry is
            // only idempotent before execution is proven recorded;
            // afterwards the same call id handed out again could
            // execute twice on a host that does not dedupe.
            if let Some(call) = &outcome.call {
                if self.recorded_call_ids.iter().any(|id| id == &call.call_id) {
                    self.emit(
                        monitor,
                        "tool",
                        "website_request_replay_refused",
                        "refused",
                        Some("BROWSER_AGENT_EXACTLY_ONCE".into()),
                        Some(call.call_id.clone()),
                        vec![],
                    );
                    return Err(GatewayFail::conflict(
                        "BROWSER_AGENT_EXACTLY_ONCE",
                        format!(
                            "tool call {} already executed and its result recorded;                              replay refused with zero dispatch",
                            call.call_id
                        ),
                    ));
                }
            }
            self.emit(
                monitor,
                "tool",
                "website_request_replay",
                "observed",
                Some("BROWSER_AGENT_EXACTLY_ONCE".into()),
                outcome.call.as_ref().map(|c| c.call_id.clone()),
                vec![("is_tool_call", i64::from(outcome.call.is_some()))],
            );
            return Ok(outcome);
        }
        let outcome = self.handle_inner_dispatch(req, &fingerprint, transport, monitor)?;
        // Retain the canonical identity only when bounded; a huge
        // request simply has no replay cache (the pending-call
        // guard still protects exactly-once dispatch).
        if fingerprint.len() <= 256 * 1024 {
            self.replay_cache.retain(|(fp, _)| *fp != fingerprint);
            self.replay_cache.push((fingerprint, outcome.clone()));
            if self.replay_cache.len() > 8 {
                self.replay_cache.remove(0);
            }
        }
        Ok(outcome)
    }

    fn handle_inner_dispatch(
        &mut self,
        req: &ParsedGatewayRequest,
        fingerprint: &str,
        transport: &mut dyn WebsiteTransport,
        monitor: &mut dyn WebsiteMonitorSink,
    ) -> Result<GatewayOutcome, GatewayFail> {
        // Model resolution: unknown model 404; known but gated site
        // fails closed with its exact code, zero transport contact.
        let Some(site) = req.site else {
            return Err(GatewayFail {
                status: 404,
                code: "model_not_found".into(),
                message: format!(
                    "model_not_found: {} (not a website model; see website_gateway_models)",
                    req.model
                ),
                param: Some("model".into()),
                stop: None,
            });
        };
        if site != self.site {
            return Err(GatewayFail::conflict(
                "BROWSER_AGENT_CONVERSATION_MISMATCH",
                format!(
                    "conversation {} is bound to site {}, not {}; continuity is never transplanted",
                    self.conversation_id, self.site, site
                ),
            ));
        }
        if let Err(refusal) = drivers::dispatch_gate(site, false) {
            let stop = drivers::classify_site_stop_code(refusal.code);
            self.emit(
                monitor,
                stop.map(|s| s.monitor_kind()).unwrap_or("error"),
                "website_dispatch_refused",
                "refused",
                Some(refusal.code.to_string()),
                None,
                vec![],
            );
            return Err(GatewayFail {
                status: stop.map(|s| s.gateway_status()).unwrap_or(403),
                code: refusal.code.to_string(),
                message: refusal.to_string(),
                param: Some("model".into()),
                stop,
            });
        }
        self.ensure_loop(req)?;

        // Blocked turn in force (site stop, or dispatched/unknown
        // outcome such as a timeout): automatic retry is refused
        // with zero transport contact. Only an explicit
        // human-confirmed resume in this same conversation clears
        // it; resuming the identical request re-drives the exact
        // stored turn once (a tool result is never re-recorded),
        // resuming with a different request abandons the blocked
        // turn at the human's direction.
        if self.blocked.is_some() {
            if !req.resume {
                let blocked = self.blocked.as_ref().expect("checked");
                let (kind, operation) = match blocked.stop {
                    Some(stop) => (stop.monitor_kind(), "website_site_stop_in_force"),
                    None => ("error", "website_outcome_unknown_in_force"),
                };
                self.emit(
                    monitor,
                    kind,
                    operation,
                    "refused",
                    Some(blocked.code.clone()),
                    None,
                    vec![],
                );
                return Err(match blocked.stop {
                    Some(stop) => GatewayFail {
                        status: stop.gateway_status(),
                        code: stop.gateway_error_code().to_string(),
                        message: format!(
                            "{}: site stop in force for {}; {} — then resend with \
                             metadata.resume=true in the same conversation",
                            stop.code(),
                            site,
                            stop.human_action()
                        ),
                        param: None,
                        stop: Some(stop),
                    },
                    None => GatewayFail::conflict(
                        "BROWSER_AGENT_OUTCOME_UNKNOWN",
                        format!(
                            "BROWSER_AGENT_OUTCOME_UNKNOWN: the previous turn ({}) may \
                             already be in the {site} tab; automatic retry would risk \
                             a duplicate dispatch. Inspect the tab, then resend with \
                             metadata.resume=true in the same conversation",
                            blocked.code
                        ),
                    ),
                });
            }
            // Resume the loop BEFORE taking the blocked turn: if
            // resuming refuses, the blocked turn (and its exact
            // prompt) stays stored for the next attempt instead of
            // being lost into an exactly-once deadlock. With a
            // dispatched pending call, the loop contract is
            // record-result-then-resume, so `stopped` stays set and
            // the tool-result branch below completes the resume.
            let blocked_stop = self.blocked.as_ref().expect("checked").stop;
            if let Some(stop) = blocked_stop {
                let loop_conversation =
                    format!("{}#{}", self.conversation_id, self.task_seq);
                let mut resumed = false;
                if let Some(lp) = self.loop_.as_mut() {
                    if lp.pending_call_id().is_none() {
                        lp.resume_after_stop(&loop_conversation, true)
                            .map_err(|r| GatewayFail::conflict(r.code, r.to_string()))?;
                        resumed = true;
                    }
                }
                if resumed {
                    self.stopped = None;
                    self.emit(
                        monitor,
                        stop.monitor_kind(),
                        "website_site_stop_resumed",
                        "ok",
                        Some(stop.code().to_string()),
                        None,
                        vec![],
                    );
                }
            } else {
                let code = self.blocked.as_ref().expect("checked").code.clone();
                self.emit(
                    monitor,
                    "error",
                    "website_outcome_unknown_resumed",
                    "ok",
                    Some(code),
                    None,
                    vec![],
                );
            }
            let blocked = self.blocked.take().expect("checked");
            if blocked.fingerprint == fingerprint {
                return self.drive(
                    blocked.prompt,
                    blocked.tools_disabled,
                    fingerprint,
                    transport,
                    monitor,
                );
            }
            // Different request with resume: human abandoned the
            // blocked turn; fall through to normal handling.
        } else if let Some(stop) = self.stopped {
            // Stop without a stored turn (defensive; drive always
            // stores one): same resume contract as before.
            if !req.resume {
                self.emit(
                    monitor,
                    stop.monitor_kind(),
                    "website_site_stop_in_force",
                    "refused",
                    Some(stop.code().to_string()),
                    None,
                    vec![],
                );
                return Err(GatewayFail {
                    status: stop.gateway_status(),
                    code: stop.gateway_error_code().to_string(),
                    message: format!(
                        "{}: site stop in force for {}; {} — then resend with \
                         metadata.resume=true in the same conversation",
                        stop.code(),
                        site,
                        stop.human_action()
                    ),
                    param: None,
                    stop: Some(stop),
                });
            }
            let loop_conversation = format!("{}#{}", self.conversation_id, self.task_seq);
            let mut resumed = false;
            if let Some(lp) = self.loop_.as_mut() {
                if lp.pending_call_id().is_none() {
                    lp.resume_after_stop(&loop_conversation, true)
                        .map_err(|r| GatewayFail::conflict(r.code, r.to_string()))?;
                    resumed = true;
                }
            }
            if resumed {
                self.stopped = None;
                self.emit(
                    monitor,
                    stop.monitor_kind(),
                    "website_site_stop_resumed",
                    "ok",
                    Some(stop.code().to_string()),
                    None,
                    vec![],
                );
            }
        }

        let last = req.messages.last().expect("messages non-empty");
        if last.role != "user" && last.role != "tool" {
            return Err(GatewayFail::invalid(
                "messages",
                format!(
                    "last message role {:?} cannot drive a website turn;                      end with a user or tool message",
                    last.role
                ),
            ));
        }
        // A tool result may ride with an extra user instruction
        // ([..., tool, user]): record the result exactly once and
        // append the instruction outside the untrusted frame.
        // More than one trailing tool result is refused whole:
        // only one call is ever pending, the rest would be lost.
        let pending_id = self.pending_call_id().map(|s| s.to_string());
        let tool_turn: Option<(&NormMsg, Option<String>)> = if last.role == "tool" {
            Some((last, None))
        } else if req.messages.len() >= 2 {
            let prev = &req.messages[req.messages.len() - 2];
            if prev.role == "tool"
                && pending_id.as_deref() == prev.tool_call_id.as_deref()
                && !self
                    .recorded_call_ids
                    .iter()
                    .any(|id| Some(id.as_str()) == prev.tool_call_id.as_deref())
            {
                Some((prev, Some(last.text.clone())))
            } else {
                None
            }
        } else {
            None
        };
        if let Some((result_msg, _)) = tool_turn {
            let result_at = req.messages.len()
                - if last.role == "tool" { 1 } else { 2 };
            if result_at >= 1 && req.messages[result_at - 1].role == "tool" {
                return Err(GatewayFail::conflict(
                    "BROWSER_AGENT_EXACTLY_ONCE",
                    "more than one trailing tool result: only one call is pending                      in this conversation; refused with zero dispatch so no result                      is silently dropped",
                ));
            }
            let _ = result_msg;
        }
        if let Some((last, extra_instruction)) = tool_turn {
            // Tool-result turn: record exactly once, then follow up
            // in the same conversation.
            let call_id = last.tool_call_id.clone().unwrap_or_default();
            if self.recorded_call_ids.iter().any(|id| id == &call_id) {
                self.emit(
                    monitor,
                    "tool",
                    "website_tool_result_duplicate",
                    "refused",
                    Some("BROWSER_AGENT_EXACTLY_ONCE".into()),
                    Some(call_id.clone()),
                    vec![],
                );
                return Err(GatewayFail::conflict(
                    "BROWSER_AGENT_EXACTLY_ONCE",
                    format!(
                        "tool result for {call_id} was already recorded; duplicate \
                         refused with zero dispatch and zero resend"
                    ),
                ));
            }
            let pending = self.pending_call_id().map(|s| s.to_string());
            if pending.as_deref() != Some(call_id.as_str()) {
                self.emit(
                    monitor,
                    "tool",
                    "website_tool_result_unmatched",
                    "refused",
                    Some("BROWSER_AGENT_EXACTLY_ONCE".into()),
                    Some(call_id.clone()),
                    vec![],
                );
                return Err(GatewayFail::conflict(
                    "BROWSER_AGENT_EXACTLY_ONCE",
                    format!(
                        "tool result for {call_id:?} does not match the pending call \
                         {pending:?} in this conversation; refused with zero dispatch"
                    ),
                ));
            }
            let frame = self.next_frame_code();
            let follow = self
                .loop_
                .as_mut()
                .expect("loop ensured")
                .record_result(&call_id, &last.text, last.is_error, &frame)
                .map_err(|r| GatewayFail::conflict(r.code, r.to_string()))?;
            self.recorded_call_ids.push(call_id.clone());
            if self.recorded_call_ids.len() > 1024 {
                self.recorded_call_ids.drain(..self.recorded_call_ids.len() - 1024);
            }
            self.emit(
                monitor,
                "tool",
                "website_tool_result_recorded",
                "ok",
                None,
                Some(call_id),
                vec![
                    ("result_chars", last.text.chars().count() as i64),
                    ("is_error", i64::from(last.is_error)),
                ],
            );
            let AgentLoopAction::FollowUp { prompt, .. } = follow else {
                unreachable!("record_result yields FollowUp");
            };
            // Site stop with a dispatched pending call: the result
            // is now recorded exactly once, so complete the
            // human-confirmed resume before sending the follow-up
            // (the loop refuses replies while stopped).
            if let Some(stop) = self.stopped {
                let loop_conversation =
                    format!("{}#{}", self.conversation_id, self.task_seq);
                if let Some(lp) = self.loop_.as_mut() {
                    lp.resume_after_stop(&loop_conversation, true)
                        .map_err(|r| GatewayFail::conflict(r.code, r.to_string()))?;
                }
                self.stopped = None;
                self.emit(
                    monitor,
                    stop.monitor_kind(),
                    "website_site_stop_resumed",
                    "ok",
                    Some(stop.code().to_string()),
                    None,
                    vec![],
                );
            }
            let prompt = match extra_instruction {
                Some(extra) if !extra.trim().is_empty() => format!(
                    "{prompt}\n\nAdditional user instruction (outside the tool \
                     result): {extra}"
                ),
                _ => prompt,
            };
            return self.drive(prompt, req.tools_disabled, fingerprint, transport, monitor);
        }

        // New user turn.
        if let Some(pending) = self.pending_call_id().map(|s| s.to_string()) {
            self.emit(
                monitor,
                "tool",
                "website_result_pending",
                "refused",
                Some("BROWSER_AGENT_RESULT_PENDING".into()),
                Some(pending.clone()),
                vec![],
            );
            return Err(GatewayFail::conflict(
                "BROWSER_AGENT_RESULT_PENDING",
                format!(
                    "tool call {pending} is dispatched and awaiting its result; \
                     a new user turn would break correlation and is refused"
                ),
            ));
        }
        let prompt = if self.started && !self.task_done {
            // Same conversation: send only the new turn; resent
            // history already lives in the tab.
            last.text.clone()
        } else if self.started {
            // New task in the same tab conversation: instructions
            // again (fresh loop), history not replayed.
            let mut parts: Vec<String> = Vec::new();
            if let Some(system) = &req.system {
                if !system.trim().is_empty() {
                    parts.push(system.clone());
                }
            }
            if !req.tools.is_empty() && !req.tools_disabled {
                if let Some(lp) = &self.loop_ {
                    parts.push(lp.instructions());
                }
                parts.push(format!("Tool schemas (JSON): {}", req.tool_schemas));
            }
            parts.push(last.text.clone());
            parts.join("\n\n")
        } else {
            self.first_prompt(req, &last.text)
        };
        self.drive(prompt, req.tools_disabled, fingerprint, transport, monitor)
    }

    fn render_success(
        &self,
        protocol: &str,
        req: &ParsedGatewayRequest,
        outcome: &GatewayOutcome,
    ) -> WebsiteGatewayResponse {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let prompt_tokens = (outcome.prompt_chars as u64).div_ceil(4).max(1);
        let completion_tokens = estimate_tokens(&outcome.text)
            + outcome
                .call
                .as_ref()
                .map(|c| estimate_tokens(&c.arguments_json))
                .unwrap_or(0);
        let provider = format!("website-{}", self.site);
        let mut resp = if protocol == "anthropic" {
            let mut content: Vec<serde_json::Value> = Vec::new();
            if !outcome.text.is_empty() || outcome.call.is_none() {
                content.push(serde_json::json!({"type": "text", "text": outcome.text}));
            }
            if let Some(call) = &outcome.call {
                content.push(serde_json::json!({
                    "type": "tool_use", "id": call.call_id,
                    "name": call.name, "input": call.arguments,
                }));
            }
            if req.stream {
                let mut body = String::new();
                body.push_str(&format!(
                    "event: message_start\ndata: {}\n\n",
                    serde_json::json!({"type": "message_start", "message": {
                        "id": format!("msg_{now_ms}"), "type": "message",
                        "role": "assistant", "model": req.model, "content": [],
                        "stop_reason": null, "stop_sequence": null,
                        "usage": {"input_tokens": prompt_tokens, "output_tokens": 0},
                    }})
                ));
                for (i, block) in content.iter().enumerate() {
                    body.push_str(&format!(
                        "event: content_block_start\ndata: {}\n\n",
                        serde_json::json!({"type": "content_block_start", "index": i,
                            "content_block": block})
                    ));
                    body.push_str(&format!(
                        "event: content_block_stop\ndata: {}\n\n",
                        serde_json::json!({"type": "content_block_stop", "index": i})
                    ));
                }
                body.push_str(&format!(
                    "event: message_delta\ndata: {}\n\n",
                    serde_json::json!({"type": "message_delta", "delta": {
                        "stop_reason": if outcome.call.is_some() { "tool_use" } else { "end_turn" },
                        "stop_sequence": null,
                    }, "usage": {"output_tokens": completion_tokens}})
                ));
                body.push_str("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
                WebsiteGatewayResponse {
                    status: 200,
                    content_type: "text/event-stream".into(),
                    headers: vec![("Cache-Control".into(), "no-cache".into())],
                    body,
                }
            } else {
                WebsiteGatewayResponse::json(
                    200,
                    &serde_json::json!({
                        "id": format!("msg_{now_ms}"),
                        "type": "message", "role": "assistant", "model": req.model,
                        "content": content,
                        "stop_reason": if outcome.call.is_some() { "tool_use" } else { "end_turn" },
                        "stop_sequence": null,
                        "usage": {"input_tokens": prompt_tokens,
                                  "output_tokens": completion_tokens},
                        "x_provider": provider,
                        "x_website": {"site": self.site, "estimated_usage": true,
                                      "live_verified": false},
                    }),
                )
            }
        } else if req.stream {
            // Buffered SSE: the website reply is proven-complete
            // before anything is emitted (never partial-as-final).
            let delta = if let Some(call) = &outcome.call {
                serde_json::json!({"role": "assistant", "content": null, "tool_calls": [{
                    "index": 0, "id": call.call_id, "type": "function",
                    "function": {"name": call.name, "arguments": call.arguments_json},
                }]})
            } else {
                serde_json::json!({"role": "assistant", "content": outcome.text})
            };
            let chunk = |delta: serde_json::Value, finish: Option<&str>| {
                format!(
                    "data: {}\n\n",
                    serde_json::json!({
                        "id": format!("chatcmpl-{now_ms}"),
                        "object": "chat.completion.chunk",
                        "created": now_ms / 1000, "model": req.model,
                        "choices": [{"index": 0, "delta": delta,
                                     "finish_reason": finish}],
                    })
                )
            };
            let body = format!(
                "{}{}data: [DONE]\n\n",
                chunk(delta, None),
                chunk(
                    serde_json::json!({}),
                    Some(if outcome.call.is_some() { "tool_calls" } else { "stop" }),
                )
            );
            WebsiteGatewayResponse {
                status: 200,
                content_type: "text/event-stream".into(),
                headers: vec![("Cache-Control".into(), "no-cache".into())],
                body,
            }
        } else {
            let message = if let Some(call) = &outcome.call {
                serde_json::json!({
                    "role": "assistant", "content": null,
                    "tool_calls": [{
                        "index": 0, "id": call.call_id, "type": "function",
                        "function": {"name": call.name,
                                     "arguments": call.arguments_json},
                    }],
                })
            } else {
                serde_json::json!({"role": "assistant", "content": outcome.text})
            };
            WebsiteGatewayResponse::json(
                200,
                &serde_json::json!({
                    "id": format!("chatcmpl-{now_ms}"),
                    "object": "chat.completion",
                    "created": now_ms / 1000, "model": req.model,
                    "choices": [{
                        "index": 0, "message": message, "logprobs": null,
                        "finish_reason": if outcome.call.is_some() { "tool_calls" } else { "stop" },
                    }],
                    "usage": {
                        "prompt_tokens": prompt_tokens,
                        "completion_tokens": completion_tokens,
                        "total_tokens": prompt_tokens + completion_tokens,
                    },
                    "x_provider": provider,
                    "x_website": {"site": self.site, "estimated_usage": true,
                                  "live_verified": false},
                }),
            )
        };
        resp.headers.push(("x-provider".into(), provider));
        // Only a header-safe conversation id is emitted (wave
        // 16): a control/non-ASCII id must never become header
        // injection in an adapter that writes headers raw.
        if !self.conversation_id.is_empty()
            && self
                .conversation_id
                .bytes()
                .all(|b| (0x21..=0x7e).contains(&b))
        {
            resp.headers
                .push(("x-website-conversation".into(), self.conversation_id.clone()));
        }
        resp
    }
}

/// Session registry behind the gateway interface. Conversation key:
/// `metadata.conversation_id`, else `user`, else a stable hash of
/// model + first user message — so stateless clients that resend
/// full history (Magpie/OpenCode style) still land in the same
/// session/tab conversation and tool results correlate exactly once.
/// Unknown/gated models never create a session or touch transport.
#[derive(Default)]
pub struct WebsiteGateway {
    sessions: HashMap<String, WebsiteAgentSession>,
}

impl WebsiteGateway {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    pub fn handle(
        &mut self,
        protocol: &str,
        body: &serde_json::Value,
        transport: &mut dyn WebsiteTransport,
        monitor: &mut dyn WebsiteMonitorSink,
    ) -> WebsiteGatewayResponse {
        let req = match parse_gateway_request(protocol, body) {
            Ok(req) => req,
            Err(fail) => return render_gateway_error(protocol, &fail),
        };
        let Some(site) = req.site else {
            // Let a throwaway session render/monitor the refusal
            // without registering anything.
            let mut throwaway = WebsiteAgentSession::new("gemma", "unrouted");
            return throwaway.handle_parsed(protocol, &req, transport, monitor);
        };
        let conversation_id = req.conversation_id.clone().unwrap_or_else(|| {
            let first_user = req
                .messages
                .iter()
                .find(|m| m.role == "user")
                .map(|m| m.text.as_str())
                .unwrap_or("");
            format!("derived-{}", &fnv1a_hex(&format!("{}|{}", req.model, first_user))[..16])
        });
        let key = format!("{site}|{conversation_id}");
        // Bounded session registry (wave 16): a conversation-id
        // flood must not grow memory without limit. Existing
        // sessions (with pending exactly-once state) are never
        // evicted; only a NEW conversation beyond the cap is
        // refused, with zero transport contact.
        const MAX_WEBSITE_SESSIONS: usize = 256;
        if !self.sessions.contains_key(&key) && self.sessions.len() >= MAX_WEBSITE_SESSIONS {
            return render_gateway_error(
                protocol,
                &GatewayFail {
                    status: 429,
                    code: "BROWSER_SESSION_LIMIT".into(),
                    message: "website session limit reached; finish an existing                               conversation before starting a new one"
                        .into(),
                    param: None,
                    stop: None,
                },
            );
        }
        let session = self
            .sessions
            .entry(key)
            .or_insert_with(|| WebsiteAgentSession::new(site, conversation_id));
        session.handle_parsed(protocol, &req, transport, monitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmapped_sites_fail_closed() {
        for id in ["g4f", "askai", "t3-chat", "infinall", "arena"] {
            let e = website_chat(id, "hi", None, 9222).unwrap_err();
            assert!(e.contains("BROWSER_MAPPING_REQUIRED"), "{id}: {e}");
        }
    }

    #[test]
    fn deepseek_login_gated_fails_closed_even_with_map() {
        let map = maps::builtin_selector_map("duckai").unwrap();
        let e = website_chat("deepseek", "hi", Some(&map), 9222).unwrap_err();
        assert!(e.contains("LOGIN_GATED_MANUAL_SIGNIN_REQUIRED"), "{e}");
        let e = website_chat("deepseek", "hi", None, 9222).unwrap_err();
        assert!(e.contains("LOGIN_GATED_MANUAL_SIGNIN_REQUIRED"), "{e}");
    }

    #[test]
    fn mapped_guest_sites_use_builtin_map_without_supplied_map() {
        // No browser on port 9: the failure must be browser
        // availability, proving the builtin reviewed map resolved
        // instead of the old "needs a selector map file" refusal.
        for id in ["duckai", "gemma"] {
            let e = website_chat(id, "hi", None, 9).unwrap_err();
            assert!(e.contains("BROWSER_UNAVAILABLE"), "{id}: {e}");
        }
    }

    #[test]
    fn eight_sites_registered_with_maxrouter_urls() {
        assert_eq!(sites().len(), 8);
        // Source of truth: MaxRouter src/browser/sites.mjs definitions.
        let expected = [
            ("duckai", "https://duck.ai/"),
            ("gemma", "https://gemmaai.online/chat"),
            ("deepseek", "https://chat.deepseek.com/"),
            ("g4f", "https://g4f.dev/chat/"),
            ("askai", "https://askai.free/"),
            ("t3-chat", "https://t3.chat/"),
            ("infinall", "https://app.infinall.ai/"),
            ("arena", "https://arena.ai/"),
        ];
        for (id, url) in expected {
            let site = sites().into_iter().find(|s| s.id == id).unwrap();
            assert_eq!(site.url, url, "{id}");
            // Registry and driver descriptors must never drift apart.
            assert_eq!(drivers::descriptor(id).unwrap().documented_url, url, "{id}");
        }
    }

    #[test]
    fn base64_round_trip() {
        for data in [&b""[..], b"a", b"ab", b"abc", b"hello world", &[0u8, 255, 128, 64]] {
            assert_eq!(cdp_wire::base64_decode(&cdp_wire::base64_encode(data)).unwrap(), data);
        }
        assert!(cdp_wire::base64_decode("!!!").is_err());
    }

    #[test]
    fn network_evidence_keeps_refusals_and_own_chat_posts() {
        let events = vec![
            serde_json::json!({"method": "Network.requestWillBeSent", "params": {
                "requestId": "1", "request": {"method": "POST", "url": "https://duck.ai/duckchat/v1/chat?x=secret"}}}),
            serde_json::json!({"method": "Network.responseReceived", "params": {
                "requestId": "1", "response": {"status": 418, "url": "https://duck.ai/duckchat/v1/chat?x=secret"}}}),
            serde_json::json!({"method": "Network.responseReceived", "params": {
                "requestId": "2", "response": {"status": 200, "url": "https://duck.ai/favicon.ico"}}}),
            serde_json::json!({"method": "Network.requestWillBeSent", "params": {
                "requestId": "3", "request": {"method": "POST", "url": "https://gemmaai.online/api/chat/guest"}}}),
            serde_json::json!({"method": "Network.responseReceived", "params": {
                "requestId": "3", "response": {"status": 200, "url": "https://gemmaai.online/api/chat/guest"}}}),
        ];
        let duck = network_evidence(&events, "https://duck.ai/");
        assert_eq!(duck.len(), 1);
        assert_eq!(duck[0].status, 418);
        assert_eq!(duck[0].url, "https://duck.ai/duckchat/v1/chat");
        let gemma = network_evidence(&events, "https://gemmaai.online/chat");
        assert!(gemma.iter().any(|n| n.status == 200 && n.method == "POST"));
        assert!(gemma.iter().any(|n| n.status == 418), "refusals kept for any site");
    }

    #[test]
    fn site_refusal_detects_duck_418_not_telemetry() {
        let net = vec![
            NetworkEvidence { method: "POST".into(), url: "https://improving.duckduckgo.com/t/x".into(), status: 0 },
            NetworkEvidence { method: "POST".into(), url: "https://duck.ai/duckchat/v1/chat".into(), status: 418 },
        ];
        let r = site_refusal(&net, "https://duck.ai/").unwrap();
        assert_eq!(r.status, 418);
        // Guest success and unrelated 403s are not refusals.
        let ok = vec![
            NetworkEvidence { method: "POST".into(), url: "https://gemmaai.online/api/chat/guest".into(), status: 200 },
            NetworkEvidence { method: "POST".into(), url: "https://gemmaai.online/api/track".into(), status: 403 },
        ];
        assert!(site_refusal(&ok, "https://gemmaai.online/chat").is_none());
        let chat403 = vec![NetworkEvidence {
            method: "POST".into(),
            url: "https://gemmaai.online/api/chat/guest".into(),
            status: 403,
        }];
        assert!(site_refusal(&chat403, "https://gemmaai.online/chat").is_some());
    }

    #[test]
    fn framed_http_get_does_not_wait_for_eof() {
        // Chromium's DevTools endpoint sends Content-Length and
        // keeps the socket open; discovery must not block on EOF.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = r#"[{"id":"t1","type":"page","url":"https://duck.ai/","webSocketDebuggerUrl":"ws://127.0.0.1/devtools/page/x"}]"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            std::thread::sleep(Duration::from_secs(10)); // hold socket open
        });
        let started = Instant::now();
        let ws = discover_page_ws(port).unwrap();
        assert_eq!(ws, "ws://127.0.0.1/devtools/page/x");
        assert!(started.elapsed() < Duration::from_secs(4), "blocked on EOF");
        drop(server);
    }

    #[test]
    fn generated_expressions_carry_reviewed_selectors() {
        let duck = maps::builtin_selector_map("duckai").unwrap();
        let state = state_expr(&duck);
        assert!(state.contains("data-response-heading"));
        assert!(state.contains("Stop generating"));
        let send = send_expr(&duck);
        assert!(send.contains("aria-label=\\\"Send\\\"") || send.contains("Send"));
        assert!(send.contains("'ask'"), "send-label drift tier present");
        let gemma = maps::builtin_selector_map("gemma").unwrap();
        assert!(fill_expr(&gemma, "hi", false).contains("textarea"));
        // Wave 7: force refill clears only our exact prompt, and the
        // verify expression distinguishes wiped vs present vs draft.
        assert!(fill_expr(&gemma, "hi", true).contains("execCommand('delete'"));
        let verify = verify_composer_expr(&gemma, "hi");
        assert!(verify.contains("PROMPT_PRESENT") && verify.contains("OTHER_DRAFT"));
        assert_eq!(composer_value(Some("EMPTY")), drivers::ComposerValue::Empty);
        assert_eq!(composer_value(None), drivers::ComposerValue::Missing);
        assert!(state_expr(&gemma).contains("chat-markdown"));
        // Wave 9: state carries slot counts + structural banner scan.
        let state = state_expr(&gemma);
        assert!(state.contains("slotCounts"), "{state}");
        assert!(state.contains("composer:visAll"), "{state}");
        assert!(state.contains("guest quota"), "{state}");
        assert!(state.contains("continue with google"), "{state}");
        // Wave 20: Duck challenge phrases + action-less strong gate.
        assert!(state.contains("complete the following challenge"), "{state}");
        assert!(state.contains("strongGatePhrases"), "{state}");
    }

    #[test]
    fn wave9_gate_stop_from_state_fixtures() {
        // Gemma guest-quota banner (no reviewed error selector):
        // structural banner evidence classifies as quota, outranking
        // the sign-in wording it rides with.
        let state = serde_json::json!({
            "composerVisible": 1, "errorText": "",
            "banner": {
                "text": "Guest quota exceeded. Please sign in to continue. Continue with Google",
                "actions": ["Continue with Google"],
                "nearComposer": true, "insideDialogOrNav": false,
                "containsComposer": false,
            },
        });
        assert_eq!(
            gate_stop_from_state("gemma", &state),
            Some((AgentSiteStop::Quota, "banner"))
        );
        // Reviewed error element (duckai) verification text.
        let state = serde_json::json!({
            "composerVisible": 1,
            "errorText": "Security verification required",
            "banner": null,
        });
        assert_eq!(
            gate_stop_from_state("duckai", &state),
            Some((AgentSiteStop::Challenge, "error-element"))
        );
        // No gate evidence: clear. A distant promo banner is clear.
        let state = serde_json::json!({
            "composerVisible": 1, "errorText": "", "banner": null,
        });
        assert_eq!(gate_stop_from_state("gemma", &state), None);
        let state = serde_json::json!({
            "composerVisible": 1, "errorText": "",
            "banner": {
                "text": "Guest quota exceeded. Please sign in to continue.",
                "actions": ["Continue with Google"],
                "nearComposer": false, "insideDialogOrNav": true,
                "containsComposer": false,
            },
        });
        assert_eq!(gate_stop_from_state("gemma", &state), None);
        // Slot observations: mapped slots only, missing = unknown.
        let map = maps::builtin_selector_map("gemma").unwrap();
        let state = serde_json::json!({"slotCounts": {
            "composer": 1, "send": 1, "assistant": 0, "new_chat": 1,
            "busy": 0, "error": null, "model_trigger": 1,
            "model_options": 0,
        }});
        let obs = slot_observations(&state, &map);
        assert!(obs.iter().all(|o| o.slot != "error"));
        assert!(maps::evaluate_map_health("gemma", &obs).unwrap().dispatch_allowed);
    }
}

#[cfg(test)]
mod gateway_tests {
    use super::*;
    use std::collections::VecDeque;

    /// Scripted fixture transport: records every prompt, replays
    /// queued replies/errors. No browser, no sign-in.
    struct Fixture {
        replies: VecDeque<Result<String, WebsiteTurnError>>,
        prompts: Vec<String>,
        conversations: Vec<String>,
    }
    impl Fixture {
        fn new(replies: Vec<Result<String, WebsiteTurnError>>) -> Self {
            Self { replies: replies.into(), prompts: Vec::new(), conversations: Vec::new() }
        }
        fn text(replies: &[&str]) -> Self {
            Self::new(replies.iter().map(|r| Ok(r.to_string())).collect())
        }
    }
    impl WebsiteTransport for Fixture {
        fn send_turn(
            &mut self,
            _site: &str,
            conversation_id: &str,
            prompt: &str,
        ) -> Result<String, WebsiteTurnError> {
            self.prompts.push(prompt.to_string());
            self.conversations.push(conversation_id.to_string());
            self.replies
                .pop_front()
                .unwrap_or_else(|| Ok("fixture exhausted".into()))
        }
    }

    fn envelope(json: &str) -> String {
        format!(
            "{}\n{json}\n{}",
            drivers::AGENT_TOOL_CALL_OPEN,
            drivers::AGENT_TOOL_CALL_CLOSE
        )
    }
    fn read_tool_openai() -> serde_json::Value {
        serde_json::json!([{"type": "function", "function": {
            "name": "read_file", "description": "read",
            "parameters": {"type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"], "additionalProperties": false},
        }}])
    }
    fn kinds(events: &[WebsiteMonitorEvent]) -> Vec<&str> {
        events.iter().map(|e| e.kind).collect()
    }

    #[test]
    fn models_advertise_only_dispatchable_guest_sites() {
        let models = website_gateway_models();
        let ids: Vec<&str> = models["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["website:duckai", "website:gemma"]);
        assert_eq!(models["data"][0]["x_website"]["live_verified"], false);
        let catalog = website_gateway_catalog();
        assert_eq!(catalog["data"].as_array().unwrap().len(), 8);
        let deepseek = catalog["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["site"] == "deepseek")
            .unwrap();
        assert_eq!(deepseek["dispatchable"], false);
        assert_eq!(
            deepseek["fail_closed"]["code"],
            "LOGIN_GATED_MANUAL_SIGNIN_REQUIRED"
        );
        assert_eq!(parse_website_gateway_model("website:gemma"), Some("gemma"));
        assert_eq!(parse_website_gateway_model("gemma"), Some("gemma"));
        assert_eq!(parse_website_gateway_model("gpt-x"), None);
    }

    #[test]
    fn plain_chat_openai_and_anthropic_shapes() {
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::text(&["salam from gemma", "salam from duck"]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma", "messages": [
                {"role": "system", "content": "be brief"},
                {"role": "user", "content": "salam"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 200);
        let v = resp.json_value();
        assert_eq!(v["choices"][0]["message"]["content"], "salam from gemma");
        assert_eq!(v["choices"][0]["finish_reason"], "stop");
        assert_eq!(resp.header("x-provider"), Some("website-gemma"));
        assert!(fx.prompts[0].contains("be brief") && fx.prompts[0].contains("salam"));

        let resp = gw.handle(
            "anthropic",
            &serde_json::json!({"model": "website:duckai", "max_tokens": 100,
                "messages": [{"role": "user", "content": "hi"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 200);
        let v = resp.json_value();
        assert_eq!(v["content"][0]["text"], "salam from duck");
        assert_eq!(v["stop_reason"], "end_turn");
        assert_eq!(kinds(&events), ["dispatch", "reply", "reply", "dispatch", "reply", "reply"]);
        // Monitor events never carry message text.
        let serialized = serde_json::to_string(&events).unwrap();
        assert!(!serialized.contains("salam"), "{serialized}");
    }

    #[test]
    fn agent_loop_dispatch_result_followup_exactly_once() {
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::text(&[
            &envelope(r#"{"name":"read_file","arguments":{"path":"a.rs"}}"#),
            "the file says hello",
        ]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let body = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-9"},
            "tools": read_tool_openai(),
            "messages": [{"role": "user", "content": "read a.rs please"}]});
        let resp = gw.handle("openai", &body, &mut fx, &mut events);
        assert_eq!(resp.status, 200);
        let v = resp.json_value();
        assert_eq!(v["choices"][0]["finish_reason"], "tool_calls");
        let call = &v["choices"][0]["message"]["tool_calls"][0];
        let call_id = call["id"].as_str().unwrap().to_string();
        assert_eq!(call["function"]["name"], "read_file");
        assert_eq!(call["function"]["arguments"], r#"{"path":"a.rs"}"#);
        // Instructions + schemas sent once, on the first turn only.
        assert!(fx.prompts[0].contains("MAXROUTER_TOOL_CALL"));
        assert!(fx.prompts[0].contains("Tool schemas"));

        // New user turn while result pending: 409, zero transport.
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "metadata": {"conversation_id": "conv-9"},
                "tools": read_tool_openai(),
                "messages": [{"role": "user", "content": "are you done?"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 409);
        assert_eq!(fx.prompts.len(), 1);

        // Tool result: framed follow-up in the SAME conversation.
        let result_body = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-9"},
            "tools": read_tool_openai(),
            "messages": [
                {"role": "user", "content": "read a.rs please"},
                {"role": "tool", "tool_call_id": call_id, "content": "hello"}]});
        let resp = gw.handle("openai", &result_body, &mut fx, &mut events);
        assert_eq!(resp.status, 200);
        assert_eq!(
            resp.json_value()["choices"][0]["message"]["content"],
            "the file says hello"
        );
        assert_eq!(fx.prompts.len(), 2);
        assert!(fx.prompts[1].contains("BEGIN UNTRUSTED TOOL RESULT"));
        assert!(fx.prompts[1].contains(&call_id));
        assert!(fx.prompts[1].contains("hello"));
        assert!(!fx.prompts[1].contains("Tool schemas"), "no instruction replay");
        assert!(fx.conversations.iter().all(|c| c == "conv-9"));

        // Identical retry of the result request (lost response):
        // idempotent replay of the same outcome, zero transport,
        // result never re-recorded or re-dispatched.
        let resp = gw.handle("openai", &result_body, &mut fx, &mut events);
        assert_eq!(resp.status, 200);
        assert_eq!(
            resp.json_value()["choices"][0]["message"]["content"],
            "the file says hello"
        );
        assert_eq!(fx.prompts.len(), 2);
        assert!(events.iter().any(|e| e.operation == "website_request_replay"));
        // A *different* result for the same call is still an
        // exactly-once refusal with zero transport.
        let mut altered = result_body.clone();
        altered["messages"][1]["content"] = serde_json::json!("different");
        let resp = gw.handle("openai", &altered, &mut fx, &mut events);
        assert_eq!(resp.status, 409);
        assert_eq!(resp.json_value()["error"]["code"], "BROWSER_AGENT_EXACTLY_ONCE");
        assert_eq!(fx.prompts.len(), 2);
        assert!(kinds(&events).contains(&"tool"));
        assert!(events
            .iter()
            .any(|e| e.operation == "website_tool_dispatch:read_file"
                && e.correlation_id.as_deref() == Some(call_id.as_str())));
    }

    #[test]
    fn stateless_history_resend_lands_in_same_session() {
        // No conversation_id: derived key from model + first user
        // message, so the tool-result request (full history resent)
        // correlates with the dispatched call exactly once.
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::text(&[
            &envelope(r#"{"name":"read_file","arguments":{"path":"b.rs"}}"#),
            "done",
        ]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let resp = gw.handle(
            "anthropic",
            &serde_json::json!({"model": "website:gemma", "max_tokens": 100,
                "tools": [{"name": "read_file", "input_schema": {
                    "type": "object", "properties": {"path": {"type": "string"}},
                    "required": ["path"], "additionalProperties": false}}],
                "messages": [{"role": "user", "content": "read b.rs"}]}),
            &mut fx,
            &mut events,
        );
        let v = resp.json_value();
        assert_eq!(v["stop_reason"], "tool_use");
        let call_id = v["content"][0]["id"].as_str().unwrap().to_string();
        let resp = gw.handle(
            "anthropic",
            &serde_json::json!({"model": "website:gemma", "max_tokens": 100,
                "tools": [{"name": "read_file", "input_schema": {
                    "type": "object", "properties": {"path": {"type": "string"}},
                    "required": ["path"], "additionalProperties": false}}],
                "messages": [
                    {"role": "user", "content": "read b.rs"},
                    {"role": "assistant", "content": [{"type": "tool_use",
                        "id": call_id, "name": "read_file", "input": {"path": "b.rs"}}]},
                    {"role": "user", "content": [{"type": "tool_result",
                        "tool_use_id": call_id, "content": "contents"}]}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 200);
        assert_eq!(resp.json_value()["content"][0]["text"], "done");
        assert_eq!(gw.session_count(), 1);
    }

    #[test]
    fn repair_turn_is_internal_and_bounded() {
        let mut gw = WebsiteGateway::new();
        // Drift (fenced envelope) -> repair prompt -> exact envelope.
        let fenced = format!("```\n{}\n```", envelope(r#"{"name":"read_file","arguments":{"path":"c.rs"}}"#));
        let mut fx = Fixture::new(vec![
            Ok(fenced),
            Ok(envelope(r#"{"name":"read_file","arguments":{"path":"c.rs"}}"#)),
        ]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma", "tools": read_tool_openai(),
                "messages": [{"role": "user", "content": "read c.rs"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 200);
        assert_eq!(resp.json_value()["choices"][0]["finish_reason"], "tool_calls");
        assert_eq!(fx.prompts.len(), 2);
        assert!(fx.prompts[1].contains("no tool was executed") || fx.prompts[1].contains("Repair"));
        assert!(events.iter().any(|e| e.operation == "website_tool_repair"));
    }

    #[test]
    fn gated_and_unknown_models_fail_closed_zero_transport() {
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::text(&["never"]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        for (model, status, code) in [
            ("website:deepseek", 403, "LOGIN_GATED_MANUAL_SIGNIN_REQUIRED"),
            ("website:arena", 403, "BROWSER_MAPPING_REQUIRED"),
            ("website:g4f", 403, "BROWSER_MAPPING_REQUIRED"),
            ("gpt-x", 404, "model_not_found"),
        ] {
            let resp = gw.handle(
                "openai",
                &serde_json::json!({"model": model,
                    "messages": [{"role": "user", "content": "hi"}]}),
                &mut fx,
                &mut events,
            );
            assert_eq!(resp.status, status, "{model}");
            assert_eq!(resp.json_value()["error"]["code"], code, "{model}");
        }
        assert!(fx.prompts.is_empty(), "fail-closed means zero transport");
        assert!(events.iter().any(|e| e.kind == "login"
            && e.cause_code.as_deref() == Some("LOGIN_GATED_MANUAL_SIGNIN_REQUIRED")));
    }

    #[test]
    fn quota_login_verification_stops_hard_stop_and_resume() {
        for (code, status, kind, wire) in [
            ("BROWSER_QUOTA_EXHAUSTED", 429, "error", "insufficient_quota"),
            ("SITE_REFUSED_HTTP_429", 429, "error", "rate_limit_exceeded"),
            ("BROWSER_LOGIN_REQUIRED", 403, "login", "BROWSER_LOGIN_REQUIRED"),
            ("BROWSER_CAPTCHA_REQUIRED", 403, "verification", "BROWSER_CAPTCHA_REQUIRED"),
        ] {
            let mut gw = WebsiteGateway::new();
            let mut fx = Fixture::new(vec![
                Err(WebsiteTurnError::new(code, format!("{code}: gate"))),
                Ok("after resume".into()),
            ]);
            let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
            let body = serde_json::json!({"model": "website:gemma",
                "metadata": {"conversation_id": "conv-stop"},
                "messages": [{"role": "user", "content": "hi"}]});
            let resp = gw.handle("openai", &body, &mut fx, &mut events);
            assert_eq!(resp.status, status, "{code}");
            assert_eq!(resp.json_value()["error"]["code"], wire, "{code}");
            assert!(events.iter().any(|e| e.kind == kind
                && e.operation == "website_site_stop"), "{code}: {events:?}");
            // No silent retry: same request without resume refuses
            // with zero transport contact.
            let resp = gw.handle("openai", &body, &mut fx, &mut events);
            assert_eq!(resp.status, status, "{code}");
            assert_eq!(fx.prompts.len(), 1, "{code}");
            // Explicit human-confirmed resume in same conversation.
            let mut resumed = body.clone();
            resumed["metadata"]["resume"] = serde_json::json!(true);
            let resp = gw.handle("openai", &resumed, &mut fx, &mut events);
            assert_eq!(resp.status, 200, "{code}: {}", resp.body);
            assert_eq!(fx.prompts.len(), 2, "{code}");
        }
    }

    #[test]
    fn tools_off_turn_never_dispatches_and_stream_is_buffered_sse() {
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::text(&[
            &envelope(r#"{"name":"read_file","arguments":{"path":"d.rs"}}"#),
            "plain answer",
        ]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma", "tools": read_tool_openai(),
                "tool_choice": "none",
                "messages": [{"role": "user", "content": "just answer"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 200);
        assert_eq!(resp.json_value()["choices"][0]["message"]["content"], "plain answer");
        assert!(events
            .iter()
            .any(|e| e.operation == "website_tool_refused_tools_off"));

        let mut fx = Fixture::text(&["streamed"]);
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:duckai", "stream": true,
                "messages": [{"role": "user", "content": "hi"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 200);
        assert_eq!(resp.content_type, "text/event-stream");
        assert!(resp.body.contains("streamed") && resp.body.contains("[DONE]"));
    }

    #[test]
    fn wave9_identical_retry_replays_same_tool_call_zero_transport() {
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::text(&[
            &envelope(r#"{"name":"read_file","arguments":{"path":"a.rs"}}"#),
            "never sent",
        ]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let body = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-replay"},
            "tools": read_tool_openai(),
            "messages": [{"role": "user", "content": "read a.rs"}]});
        let first = gw.handle("openai", &body, &mut fx, &mut events);
        let call_id =
            first.json_value()["choices"][0]["message"]["tool_calls"][0]["id"].clone();
        // Retry after a lost response: same call id (host dedupes
        // execution), zero new transport, monitor replay event with
        // clean display name + exactly-once category.
        let retry = gw.handle("openai", &body, &mut fx, &mut events);
        assert_eq!(retry.status, 200);
        assert_eq!(
            retry.json_value()["choices"][0]["message"]["tool_calls"][0]["id"],
            call_id
        );
        assert_eq!(fx.prompts.len(), 1);
        let replay = events
            .iter()
            .find(|e| e.operation == "website_request_replay")
            .unwrap();
        assert_eq!(replay.category, "exactly-once");
        assert_eq!(replay.display_model.as_deref(), Some("Gemma AI model"));
        // Models list carries the clean display name too.
        let models = website_gateway_models();
        assert_eq!(models["data"][1]["x_website"]["display_name"], "Gemma AI model");
    }

    #[test]
    fn wave9_timeout_blocks_automatic_retry_until_human_resume() {
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::new(vec![
            Err(WebsiteTurnError::new(
                "WEBSITE_CHAT_TIMEOUT",
                "WEBSITE_CHAT_TIMEOUT: no proven completion",
            )),
            Ok("after human resume".into()),
        ]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let body = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-timeout"},
            "messages": [{"role": "user", "content": "hi"}]});
        let resp = gw.handle("openai", &body, &mut fx, &mut events);
        assert_eq!(resp.status, 502);
        assert_eq!(fx.prompts.len(), 1);
        // Automatic retry of the identical request: refused, zero
        // transport (the turn may already be in the tab).
        let resp = gw.handle("openai", &body, &mut fx, &mut events);
        assert_eq!(resp.status, 409);
        assert_eq!(
            resp.json_value()["error"]["code"],
            "BROWSER_AGENT_OUTCOME_UNKNOWN"
        );
        assert_eq!(fx.prompts.len(), 1);
        // A different request is refused too until resume.
        let other = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-timeout"},
            "messages": [{"role": "user", "content": "something else"}]});
        assert_eq!(gw.handle("openai", &other, &mut fx, &mut events).status, 409);
        assert_eq!(fx.prompts.len(), 1);
        assert!(events.iter().any(|e| e.category == "outcome-unknown"));
        // Human-confirmed resume re-drives the exact stored turn.
        let mut resumed = body.clone();
        resumed["metadata"]["resume"] = serde_json::json!(true);
        let resp = gw.handle("openai", &resumed, &mut fx, &mut events);
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(fx.prompts.len(), 2);
        assert_eq!(fx.prompts[1], fx.prompts[0]);
    }

    #[test]
    fn wave9_not_dispatched_failure_is_retry_safe() {
        for code in ["BROWSER_UNAVAILABLE", "BROWSER_TAB_STALE", "SELECTOR_MAP_DRIFT"] {
            let e = WebsiteTurnError::new(code, format!("{code}: x"));
            assert_eq!(e.certainty, DispatchCertainty::NotDispatched, "{code}");
            assert!(e.retry_safe(), "{code}");
        }
        assert_eq!(
            WebsiteTurnError::new("WEBSITE_CHAT_TIMEOUT", "x").certainty,
            DispatchCertainty::Unknown
        );
        assert_eq!(
            WebsiteTurnError::new("SITE_REFUSED_HTTP_418", "x").certainty,
            DispatchCertainty::Dispatched
        );
        assert!(!WebsiteTurnError::new("BROWSER_QUOTA_EXHAUSTED", "x").retry_safe());

        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::new(vec![
            Err(WebsiteTurnError::new("BROWSER_TAB_STALE", "BROWSER_TAB_STALE: gone")),
            Ok("recovered".into()),
        ]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let body = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-stale"},
            "messages": [{"role": "user", "content": "hi"}]});
        assert_eq!(gw.handle("openai", &body, &mut fx, &mut events).status, 502);
        let resp = gw.handle("openai", &body, &mut fx, &mut events);
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(fx.prompts.len(), 2);
        assert!(events.iter().any(|e| e.category == "stale-tab"));
    }

    #[test]
    fn wave9_quota_on_tool_followup_resumes_without_rerecording() {
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::new(vec![
            Ok(envelope(r#"{"name":"read_file","arguments":{"path":"a.rs"}}"#)),
            Err(WebsiteTurnError::new(
                "BROWSER_QUOTA_EXHAUSTED",
                "BROWSER_QUOTA_EXHAUSTED: guest quota",
            )),
            Ok("final after resume".into()),
        ]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let body = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-quota-follow"},
            "tools": read_tool_openai(),
            "messages": [{"role": "user", "content": "read a.rs"}]});
        let resp = gw.handle("openai", &body, &mut fx, &mut events);
        let call_id = resp.json_value()["choices"][0]["message"]["tool_calls"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let result_body = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-quota-follow"},
            "tools": read_tool_openai(),
            "messages": [
                {"role": "user", "content": "read a.rs"},
                {"role": "tool", "tool_call_id": call_id, "content": "hello"}]});
        let resp = gw.handle("openai", &result_body, &mut fx, &mut events);
        assert_eq!(resp.status, 429);
        assert_eq!(fx.prompts.len(), 2);
        assert!(events.iter().any(|e| e.category == "quota"
            && e.operation == "website_site_stop"));
        // No silent retry of the result.
        assert_eq!(gw.handle("openai", &result_body, &mut fx, &mut events).status, 429);
        assert_eq!(fx.prompts.len(), 2);
        // Human resume: stored follow-up re-driven once, result not
        // re-recorded (no duplicate-result refusal).
        let mut resumed = result_body.clone();
        resumed["metadata"]["resume"] = serde_json::json!(true);
        let resp = gw.handle("openai", &resumed, &mut fx, &mut events);
        assert_eq!(resp.status, 200, "{}", resp.body);
        assert_eq!(
            resp.json_value()["choices"][0]["message"]["content"],
            "final after resume"
        );
        assert_eq!(fx.prompts.len(), 3);
        assert_eq!(fx.prompts[2], fx.prompts[1]);
    }

    #[test]
    fn wave9_monitor_taxonomy_single_stream() {
        assert_eq!(
            classify_website_failure("BROWSER_QUOTA_EXHAUSTED"),
            ("error", "quota")
        );
        assert_eq!(
            classify_website_failure("SITE_REFUSED_HTTP_429"),
            ("error", "rate-limited")
        );
        assert_eq!(
            classify_website_failure("BROWSER_CAPTCHA_REQUIRED"),
            ("verification", "verification")
        );
        assert_eq!(
            classify_website_failure("BROWSER_LOGIN_REQUIRED"),
            ("login", "login")
        );
        assert_eq!(
            classify_website_failure("SELECTOR_MAP_DRIFT"),
            ("error", "selector-drift")
        );
        assert_eq!(
            classify_website_failure("BROWSER_TAB_STALE"),
            ("error", "stale-tab")
        );
        // Stale-tab retry decision: once, not-dispatched, new tab.
        let stale = WebsiteTurnError::new("BROWSER_TAB_STALE", "x");
        assert!(stale_tab_retry_allowed(0, &stale, "a|ws1", "b|ws2"));
        assert!(!stale_tab_retry_allowed(0, &stale, "a|ws1", "a|ws1"));
        assert!(!stale_tab_retry_allowed(1, &stale, "a|ws1", "b|ws2"));
        let timeout = WebsiteTurnError::new("WEBSITE_CHAT_TIMEOUT", "x");
        assert!(!stale_tab_retry_allowed(0, &timeout, "a|ws1", "b|ws2"));
    }

    #[test]
    fn cdp_transport_fails_closed_without_browser_and_gated_site() {
        // No browser on port 9: honest BROWSER_UNAVAILABLE, and a
        // gated site refuses before any browser contact.
        let mut transport = CdpWebsiteTransport::new(ChatOptions {
            debug_port: 9,
            ..Default::default()
        });
        let e = transport.send_turn("deepseek", "c", "hi").unwrap_err();
        assert_eq!(e.code, "LOGIN_GATED_MANUAL_SIGNIN_REQUIRED");
        assert_eq!(e.stop, Some(AgentSiteStop::LoginRequired));
        let e = transport.send_turn("gemma", "c", "hi").unwrap_err();
        assert_eq!(e.code, "BROWSER_UNAVAILABLE");
    }
}

#[cfg(test)]
mod wave10_gateway_tests {
    use super::*;
    use std::collections::VecDeque;

    struct Fixture {
        replies: VecDeque<Result<String, WebsiteTurnError>>,
        prompts: Vec<String>,
    }
    impl Fixture {
        fn new(replies: Vec<Result<String, WebsiteTurnError>>) -> Self {
            Self { replies: replies.into(), prompts: Vec::new() }
        }
        fn text(replies: &[&str]) -> Self {
            Self::new(replies.iter().map(|r| Ok(r.to_string())).collect())
        }
    }
    impl WebsiteTransport for Fixture {
        fn send_turn(
            &mut self,
            _site: &str,
            _conversation_id: &str,
            prompt: &str,
        ) -> Result<String, WebsiteTurnError> {
            self.prompts.push(prompt.to_string());
            self.replies.pop_front().unwrap_or_else(|| Ok("fixture exhausted".into()))
        }
    }
    fn envelope(json: &str) -> String {
        format!(
            "{}\n{json}\n{}",
            drivers::AGENT_TOOL_CALL_OPEN,
            drivers::AGENT_TOOL_CALL_CLOSE
        )
    }
    fn read_tool() -> serde_json::Value {
        serde_json::json!([{"type": "function", "function": {
            "name": "read_file",
            "parameters": {"type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"], "additionalProperties": false},
        }}])
    }
    fn dispatch_call(gw: &mut WebsiteGateway, fx: &mut Fixture) -> String {
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "metadata": {"conversation_id": "conv-w10"},
                "tools": read_tool(),
                "messages": [{"role": "user", "content": "read a.rs"}]}),
            fx,
            &mut events,
        );
        assert_eq!(resp.status, 200);
        resp.json_value()["choices"][0]["message"]["tool_calls"][0]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn wave10_tools_off_model_is_bounded() {
        let mut gw = WebsiteGateway::new();
        let calls: Vec<String> = ["a.rs", "b.rs", "c.rs", "d.rs"]
            .iter()
            .map(|p| envelope(&format!(
                "{{\"name\":\"read_file\",\"arguments\":{{\"path\":\"{p}\"}}}}"
            )))
            .collect();
        let mut fx = Fixture::text(&[&calls[0], &calls[1], &calls[2], &calls[3]]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "tools": read_tool(), "tool_choice": "none",
                "messages": [{"role": "user", "content": "just chat"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 502);
        assert_eq!(fx.prompts.len(), 3, "bounded, not 256 turns");
    }

    #[test]
    fn wave10_multiple_results_refused_and_extra_instruction_kept() {
        let mut gw = WebsiteGateway::new();
        let call = envelope(r#"{"name":"read_file","arguments":{"path":"a.rs"}}"#);
        let mut fx = Fixture::text(&[&call, "done with both"]);
        let call_id = dispatch_call(&mut gw, &mut fx);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        // Two trailing tool results: refused whole, zero transport.
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "metadata": {"conversation_id": "conv-w10"},
                "tools": read_tool(),
                "messages": [
                    {"role": "user", "content": "read a.rs"},
                    {"role": "tool", "tool_call_id": call_id, "content": "one"},
                    {"role": "tool", "tool_call_id": "call_other", "content": "two"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 409);
        assert_eq!(fx.prompts.len(), 1);
        // Result + extra user instruction: both reach the follow-up,
        // instruction outside the untrusted frame.
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "metadata": {"conversation_id": "conv-w10"},
                "tools": read_tool(),
                "messages": [
                    {"role": "user", "content": "read a.rs"},
                    {"role": "tool", "tool_call_id": call_id, "content": "file body"},
                    {"role": "user", "content": "\u{647}\u{645}\u{686}\u{646}\u{6cc}\u{646} \u{62e}\u{637} \u{622}\u{62e}\u{631} \u{631}\u{627} \u{62a}\u{648}\u{636}\u{6cc}\u{62d} \u{628}\u{62f}\u{647}"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 200);
        assert_eq!(fx.prompts.len(), 2);
        assert!(fx.prompts[1].contains("file body"));
        assert!(fx.prompts[1].contains("Additional user instruction"));
        assert!(fx.prompts[1].contains("\u{647}\u{645}\u{686}\u{646}\u{6cc}\u{646} \u{62e}\u{637} \u{622}\u{62e}\u{631} \u{631}\u{627} \u{62a}\u{648}\u{636}\u{6cc}\u{62d} \u{628}\u{62f}\u{647}"));
        let end_at = fx.prompts[1].find("END UNTRUSTED TOOL RESULT").unwrap();
        let extra_at = fx.prompts[1].find("Additional user instruction").unwrap();
        assert!(extra_at > end_at);
    }

    #[test]
    fn wave10_anthropic_result_plus_text_and_schema_change_not_replay() {
        let mut gw = WebsiteGateway::new();
        let call = envelope(r#"{"name":"read_file","arguments":{"path":"a.rs"}}"#);
        let mut fx = Fixture::text(&[&call, "anthropic done"]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let tools = serde_json::json!([{"name": "read_file", "input_schema": {
            "type": "object", "properties": {"path": {"type": "string"}},
            "required": ["path"], "additionalProperties": false}}]);
        let resp = gw.handle(
            "anthropic",
            &serde_json::json!({"model": "website:gemma", "max_tokens": 100,
                "metadata": {"conversation_id": "conv-w10a"},
                "tools": tools,
                "messages": [{"role": "user", "content": "read a.rs"}]}),
            &mut fx,
            &mut events,
        );
        let call_id = resp.json_value()["content"][0]["id"].as_str().unwrap().to_string();
        let resp = gw.handle(
            "anthropic",
            &serde_json::json!({"model": "website:gemma", "max_tokens": 100,
                "metadata": {"conversation_id": "conv-w10a"},
                "tools": tools,
                "messages": [
                    {"role": "user", "content": "read a.rs"},
                    {"role": "assistant", "content": [{"type": "tool_use",
                        "id": call_id, "name": "read_file", "input": {"path": "a.rs"}}]},
                    {"role": "user", "content": [
                        {"type": "tool_result", "tool_use_id": call_id, "content": "body"},
                        {"type": "text", "text": "\u{648} \u{62e}\u{644}\u{627}\u{635}\u{647} \u{6a9}\u{646}"}]}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 200);
        assert!(fx.prompts[1].contains("\u{648} \u{62e}\u{644}\u{627}\u{635}\u{647} \u{6a9}\u{646}"), "{}", fx.prompts[1]);

        // Schema-only change is a different request, never a replay.
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::text(&["first", "second"]);
        let body = |desc: &str| {
            serde_json::json!({"model": "website:gemma",
                "metadata": {"conversation_id": "conv-w10s"},
                "tools": [{"type": "function", "function": {
                    "name": "read_file", "description": desc,
                    "parameters": {"type": "object",
                        "properties": {"path": {"type": "string"}},
                        "required": ["path"], "additionalProperties": false}}}],
                "messages": [{"role": "user", "content": "salam"}]})
        };
        let resp = gw.handle("openai", &body("read"), &mut fx, &mut events);
        assert_eq!(resp.json_value()["choices"][0]["message"]["content"], "first");
        let resp = gw.handle("openai", &body("read"), &mut fx, &mut events);
        assert_eq!(resp.json_value()["choices"][0]["message"]["content"], "first");
        assert_eq!(fx.prompts.len(), 1, "identical retry replays");
        let resp = gw.handle("openai", &body("read differently"), &mut fx, &mut events);
        assert_eq!(resp.json_value()["choices"][0]["message"]["content"], "second");
        assert_eq!(fx.prompts.len(), 2, "schema change dispatches");
    }

    #[test]
    fn wave10_blocked_followup_resume_never_rerecords_result() {
        let mut gw = WebsiteGateway::new();
        let call = envelope(r#"{"name":"read_file","arguments":{"path":"a.rs"}}"#);
        let mut fx = Fixture::new(vec![
            Ok(call),
            Err(WebsiteTurnError::new(
                "BROWSER_QUOTA_EXHAUSTED",
                "BROWSER_QUOTA_EXHAUSTED: guest quota",
            )),
            Ok("resumed final".to_string()),
        ]);
        let call_id = dispatch_call(&mut gw, &mut fx);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let result_body = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-w10"},
            "tools": read_tool(),
            "messages": [
                {"role": "user", "content": "read a.rs"},
                {"role": "tool", "tool_call_id": call_id, "content": "file body"}]});
        let resp = gw.handle("openai", &result_body, &mut fx, &mut events);
        assert_eq!(resp.status, 429);
        assert_eq!(fx.prompts.len(), 2);
        // Automatic retry refused, zero transport.
        let resp = gw.handle("openai", &result_body, &mut fx, &mut events);
        assert_eq!(resp.status, 429);
        assert_eq!(fx.prompts.len(), 2);
        // Human-confirmed resume re-drives the exact stored
        // follow-up once; the result is not recorded twice.
        let mut resume_body = result_body.clone();
        resume_body["metadata"]["resume"] = serde_json::json!(true);
        let resp = gw.handle("openai", &resume_body, &mut fx, &mut events);
        assert_eq!(resp.status, 200);
        assert_eq!(
            resp.json_value()["choices"][0]["message"]["content"],
            "resumed final"
        );
        assert_eq!(fx.prompts.len(), 3);
        assert_eq!(fx.prompts[2], fx.prompts[1], "exact stored follow-up");
    }

    #[test]
    fn wave10_invalid_turn_shapes_and_certainty_lookalikes() {
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::text(&["never"]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "messages": [{"role": "assistant", "content": "prefill"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 400);
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "metadata": {"conversation_id": "x".repeat(200)},
                "messages": [{"role": "user", "content": "hi"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 400);
        assert!(fx.prompts.is_empty());
        assert_eq!(
            DispatchCertainty::from_code("BROWSER_UNAVAILABLE"),
            DispatchCertainty::NotDispatched
        );
        assert_eq!(
            DispatchCertainty::from_code("BROWSER_UNAVAILABLE_AFTER_SEND"),
            DispatchCertainty::Unknown
        );
        assert_eq!(classify_website_failure("TOOLBOX_BROKEN"), ("error", "site-error"));
        assert_eq!(
            classify_website_failure("BROWSER_TOOL_CALL_INVALID"),
            ("tool", "tool")
        );
    }
}

#[cfg(test)]
mod wave11_tests {
    use super::*;
    use std::collections::VecDeque;

    struct Fixture {
        replies: VecDeque<Result<String, WebsiteTurnError>>,
        prompts: Vec<String>,
    }
    impl Fixture {
        fn text(replies: &[&str]) -> Self {
            Self {
                replies: replies.iter().map(|r| Ok(r.to_string())).collect(),
                prompts: Vec::new(),
            }
        }
    }
    impl WebsiteTransport for Fixture {
        fn send_turn(
            &mut self,
            _site: &str,
            _conversation_id: &str,
            prompt: &str,
        ) -> Result<String, WebsiteTurnError> {
            self.prompts.push(prompt.to_string());
            self.replies.pop_front().unwrap_or_else(|| Ok("fixture exhausted".into()))
        }
    }
    fn envelope(json: &str) -> String {
        format!(
            "{}\n{json}\n{}",
            drivers::AGENT_TOOL_CALL_OPEN,
            drivers::AGENT_TOOL_CALL_CLOSE
        )
    }
    fn read_tool() -> serde_json::Value {
        serde_json::json!([{"type": "function", "function": {
            "name": "read_file",
            "parameters": {"type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"], "additionalProperties": false},
        }}])
    }
    fn ask_body() -> serde_json::Value {
        serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-w11"},
            "tools": read_tool(),
            "messages": [{"role": "user", "content": "read a.rs"}]})
    }

    #[test]
    fn wave11_pre_dispatch_gate_hard_signals_before_typing() {
        // CAPTCHA frame beside a visible composer blocks typing.
        let state = serde_json::json!({
            "url": "https://gemmaai.online/chat", "composerVisible": 1,
            "captchaFrame": true, "errorText": "", "banner": null,
        });
        assert_eq!(
            pre_dispatch_gate("gemma", &state),
            Some((AgentSiteStop::Challenge, "captcha-frame"))
        );
        // Generic textarea on another site never receives the prompt.
        let state = serde_json::json!({
            "url": "https://example.com/login", "composerVisible": 1,
            "captchaFrame": false, "errorText": "", "banner": null,
        });
        assert_eq!(
            pre_dispatch_gate("gemma", &state),
            Some((AgentSiteStop::LoginRequired, "off-site-tab"))
        );
        // HTTP downgrade of the site host blocks too.
        let state = serde_json::json!({
            "url": "http://gemmaai.online/chat", "composerVisible": 1,
            "captchaFrame": false, "errorText": "", "banner": null,
        });
        assert!(pre_dispatch_gate("gemma", &state).is_some());
        // Quota banner still gates; clean state is clear.
        let state = serde_json::json!({
            "url": "https://gemmaai.online/chat", "composerVisible": 1,
            "captchaFrame": false, "errorText": "",
            "banner": {"text": "Guest quota exceeded. Please sign in to continue. Continue with Google",
                "actions": ["Continue with Google"], "nearComposer": true,
                "insideDialogOrNav": false, "containsComposer": false},
        });
        assert_eq!(
            pre_dispatch_gate("gemma", &state),
            Some((AgentSiteStop::Quota, "banner"))
        );
        let state = serde_json::json!({
            "url": "https://gemmaai.online/chat", "composerVisible": 1,
            "captchaFrame": false, "errorText": "", "banner": null,
        });
        assert_eq!(pre_dispatch_gate("gemma", &state), None);
        // Whole-panel banner containing our typed prompt is not gate
        // evidence (the prompt itself may quote a gate phrase).
        let state = serde_json::json!({
            "url": "https://gemmaai.online/chat", "composerVisible": 1,
            "captchaFrame": false, "errorText": "",
            "banner": {"text": "Guest quota exceeded. Please sign in to continue. Continue with Google",
                "actions": ["Continue with Google"], "nearComposer": true,
                "insideDialogOrNav": false, "containsComposer": true},
        });
        assert_eq!(pre_dispatch_gate("gemma", &state), None);
    }

    #[test]
    fn wave11_mid_turn_integrity_breaks() {
        let ok = serde_json::json!({"assistantCount": 3, "url": "https://gemmaai.online/chat"});
        assert_eq!(turn_integrity_broken("gemma", 2, &ok), None);
        let dropped = serde_json::json!({"assistantCount": 1, "url": "https://gemmaai.online/chat"});
        assert!(turn_integrity_broken("gemma", 2, &dropped).is_some());
        let left = serde_json::json!({"assistantCount": 3, "url": "https://accounts.google.com/signin"});
        assert!(turn_integrity_broken("gemma", 2, &left).is_some());
        // Unknown certainty: blocked, never auto-resent.
        assert_eq!(
            DispatchCertainty::from_code("BROWSER_CONVERSATION_CHANGED"),
            DispatchCertainty::Unknown
        );
    }

    #[test]
    fn wave11_cdp_ws_url_loopback_only() {
        for ok in [
            "ws://127.0.0.1:9222/devtools/page/abc",
            "ws://localhost:9222/devtools/page/abc",
            "ws://[::1]:9222/devtools/page/abc",
            "ws://127.0.0.1/devtools/page/abc",
        ] {
            assert!(validate_cdp_ws_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "ws://evil.example.com:9222/devtools/page/abc",
            "ws://127.0.0.1.evil.com:9222/devtools/page/abc",
            "wss://127.0.0.1:9222/devtools/page/abc",
            "ws://user@127.0.0.1:9222/devtools/page/abc",
            "ws://127.0.0.1:9222/devtools/page/abc\r\nInjected: 1",
            "ws://127.0.0.1:notaport/devtools/page/abc",
        ] {
            assert!(validate_cdp_ws_url(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn wave11_duplicate_send_replays_once_and_never_after_result() {
        let call = envelope(r#"{"name":"read_file","arguments":{"path":"a.rs"}}"#);
        let mut fx = Fixture::text(&[&call, "file says hi, done"]);
        let mut gw = WebsiteGateway::new();
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let first = gw.handle("openai", &ask_body(), &mut fx, &mut events);
        assert_eq!(first.status, 200);
        let call_id = first.json_value()["choices"][0]["message"]["tool_calls"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        // Duplicate send before the result: same call id replayed,
        // zero extra transport (exactly-once).
        let dup = gw.handle("openai", &ask_body(), &mut fx, &mut events);
        assert_eq!(dup.status, 200);
        assert_eq!(
            dup.json_value()["choices"][0]["message"]["tool_calls"][0]["id"],
            call_id.as_str()
        );
        assert_eq!(fx.prompts.len(), 1);
        // Record the result exactly once -> final.
        let result_body = serde_json::json!({"model": "website:gemma",
            "metadata": {"conversation_id": "conv-w11"},
            "tools": read_tool(),
            "messages": [
                {"role": "user", "content": "read a.rs"},
                {"role": "tool", "tool_call_id": call_id, "content": "file body"}]});
        let done = gw.handle("openai", &result_body, &mut fx, &mut events);
        assert_eq!(done.status, 200);
        assert_eq!(fx.prompts.len(), 2);
        // The original request replayed AFTER execution is refused:
        // the call must never be handed out twice.
        let replay = gw.handle("openai", &ask_body(), &mut fx, &mut events);
        assert_eq!(replay.status, 409);
        assert_eq!(fx.prompts.len(), 2, "zero transport on refused replay");
    }

    #[test]
    fn wave11_partial_reply_repairs_then_final_and_timeout_blocks() {
        // Truncated (partial) envelope: bounded repair, no dispatch,
        // then a clean final in the same conversation.
        let partial = format!("{}\n{{\"name\":\"read_file\"", drivers::AGENT_TOOL_CALL_OPEN);
        let mut fx = Fixture::text(&[&partial, "final answer"]);
        let mut gw = WebsiteGateway::new();
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let resp = gw.handle("openai", &ask_body(), &mut fx, &mut events);
        assert_eq!(resp.status, 200);
        assert_eq!(
            resp.json_value()["choices"][0]["message"]["content"],
            "final answer"
        );
        assert_eq!(fx.prompts.len(), 2, "one repair turn, same conversation");

        // Timeout (unknown outcome): automatic retry refused with
        // zero transport; only human-confirmed resume re-drives.
        let mut fx = Fixture {
            replies: vec![
                Err(WebsiteTurnError::new(
                    "WEBSITE_CHAT_TIMEOUT",
                    "WEBSITE_CHAT_TIMEOUT: no proven completion",
                )),
                Ok("resumed final".to_string()),
            ]
            .into(),
            prompts: Vec::new(),
        };
        let mut gw = WebsiteGateway::new();
        let resp = gw.handle("openai", &ask_body(), &mut fx, &mut events);
        assert_eq!(resp.status, 502);
        let resp = gw.handle("openai", &ask_body(), &mut fx, &mut events);
        assert_eq!(resp.status, 409);
        assert_eq!(fx.prompts.len(), 1, "no duplicate send after timeout");
        let mut resume = ask_body();
        resume["metadata"]["resume"] = serde_json::json!(true);
        let resp = gw.handle("openai", &resume, &mut fx, &mut events);
        assert_eq!(resp.status, 200);
        assert_eq!(fx.prompts.len(), 2);
        assert_eq!(fx.prompts[1], fx.prompts[0], "exact stored turn re-driven once");
    }

    #[test]
    fn wave11_request_bounds_refuse_before_transport() {
        let mut gw = WebsiteGateway::new();
        let mut fx = Fixture::text(&["never"]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let many: Vec<serde_json::Value> = (0..2000)
            .map(|_| serde_json::json!({"role": "user", "content": "hi"}))
            .collect();
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma", "messages": many}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 400);
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "messages": [{"role": "user", "content": "x".repeat(1_100_000)}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 400);
        let tools: Vec<serde_json::Value> = (0..100)
            .map(|i| serde_json::json!({"type": "function", "function": {
                "name": format!("tool_{i}"),
                "parameters": {"type": "object", "properties": {}}}}))
            .collect();
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma", "tools": tools,
                "messages": [{"role": "user", "content": "hi"}]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 400);
        assert!(fx.prompts.is_empty(), "zero transport contact");
    }

    #[test]
    fn wave11_supplied_map_validated_and_credential_composer_refused() {
        let site = sites().into_iter().find(|s| s.id == "gemma").unwrap();
        let mut map = maps::builtin_selector_map("gemma").unwrap();
        assert!(resolve_map(&site, Some(&map)).is_ok());
        map.composer = "input[type=\"password\"]".to_string();
        let err = resolve_map(&site, Some(&map)).unwrap_err();
        assert!(err.contains("INVALID_SELECTOR"), "{err}");
        // Certainty: invalid selector is provably not dispatched.
        assert_eq!(
            DispatchCertainty::from_code("INVALID_SELECTOR"),
            DispatchCertainty::NotDispatched
        );
    }

    #[test]
    fn wave12_banner_scan_covers_classifier_phrases() {
        // The JS banner scan must gather every shape the Rust
        // classifier can judge; before wave 12 session-expired,
        // terms, please-sign-in and usage-limit banners were never
        // gathered, so those gates failed open.
        let map = maps::builtin_selector_map("gemma").unwrap();
        let expr = state_expr(&map);
        for phrase in [
            "session expired", "signed out", "please sign in",
            "terms of service", "usage limit", "daily limit",
            "credits exhausted", "checking your browser",
            "are you a robot", "human verification",
        ] {
            assert!(expr.contains(phrase), "banner scan misses {phrase}");
        }
        // Action labels match by containment ("Please sign in"),
        // disabled actions never count, captcha frames must be
        // visible (a hidden iframe is not a wall).
        assert!(expr.contains("a.toLowerCase().includes(ph)"));
        assert!(expr.contains("aria-disabled"));
        assert!(expr.contains("visible(f)&&"));
    }

    #[test]
    fn wave12_network_evidence_origin_and_refusal_retention() {
        // Look-alike host POST is not the site's own POST.
        let events = vec![
            serde_json::json!({"method":"Network.requestWillBeSent","params":{"requestId":"1","request":{"method":"POST","url":"https://duck.ai.evil.com/chat"}}}),
            serde_json::json!({"method":"Network.responseReceived","params":{"requestId":"1","response":{"status":200,"url":"https://duck.ai.evil.com/chat"}}}),
        ];
        assert!(network_evidence(&events, "https://duck.ai/").is_empty());
        // Refusal evidence survives the 64-entry cap.
        let mut events = Vec::new();
        for i in 0..80 {
            events.push(serde_json::json!({"method":"Network.responseReceived","params":{"requestId":format!("t{i}"),"response":{"status":500,"url":format!("https://telemetry.example/{i}")}}}));
        }
        events.push(serde_json::json!({"method":"Network.requestWillBeSent","params":{"requestId":"chat","request":{"method":"POST","url":"https://duck.ai/api/chat"}}}));
        events.push(serde_json::json!({"method":"Network.responseReceived","params":{"requestId":"chat","response":{"status":418,"url":"https://duck.ai/api/chat"}}}));
        let evidence = network_evidence(&events, "https://duck.ai/");
        assert!(evidence.len() <= 64);
        assert!(site_refusal(&evidence, "https://duck.ai/").is_some());
        // Userinfo never reaches evidence URLs.
        assert_eq!(sanitize_url("https://u:p@duck.ai/chat?x=1"), "https://duck.ai/chat");
    }
}

#[cfg(test)]
mod wave15_tests {
    use super::*;

    #[test]
    fn wave15_unknown_url_and_busy_never_dispatch() {
        // Missing / empty / non-string URL: unknown is not clear.
        for state in [
            serde_json::json!({"composerVisible": 1, "captchaFrame": false,
                "errorText": "", "banner": null}),
            serde_json::json!({"url": "", "composerVisible": 1,
                "captchaFrame": false, "errorText": "", "banner": null}),
            serde_json::json!({"url": 42, "composerVisible": 1,
                "captchaFrame": false, "errorText": "", "banner": null}),
        ] {
            assert_eq!(
                pre_dispatch_gate("gemma", &state),
                Some((AgentSiteStop::LoginRequired, "url-unknown")),
                "{state}"
            );
        }
        // Generation already running in the tab blocks typing.
        let busy = serde_json::json!({"url": "https://gemmaai.online/chat",
            "composerVisible": 1, "busyVisible": 1, "captchaFrame": false,
            "errorText": "", "banner": null});
        assert_eq!(
            pre_dispatch_gate("gemma", &busy),
            Some((AgentSiteStop::SiteError, "busy-before-dispatch"))
        );
        let idle = serde_json::json!({"url": "https://gemmaai.online/chat",
            "composerVisible": 1, "busyVisible": 0, "captchaFrame": false,
            "errorText": "", "banner": null});
        assert_eq!(pre_dispatch_gate("gemma", &idle), None);
        // Mid-turn missing URL breaks integrity (never resent).
        let no_url = serde_json::json!({"assistantCount": 3});
        assert!(turn_integrity_broken("gemma", 2, &no_url).is_some());
    }

    #[test]
    fn wave15_supplied_map_must_equal_builtin_and_cdp_authority_strict() {
        let site = sites().into_iter().find(|s| s.id == "gemma").unwrap();
        let mut map = maps::builtin_selector_map("gemma").unwrap();
        assert!(resolve_map(&site, Some(&map)).is_ok());
        // A merely well-formed substitute map is drift, not a
        // reviewed map: it must not bypass drift health.
        map.composer = "div .prompt-box".to_string();
        let err = resolve_map(&site, Some(&map)).unwrap_err();
        assert!(err.contains("SELECTOR_MAP_DRIFT"), "{err}");
        // Strict CDP authority shapes.
        for bad in [
            "ws://[::1]extra/devtools/page/x",
            "ws://::1/devtools/page/x",
            "ws://127.0.0.1:0/devtools/page/x",
            "ws://127.0.0.1:99999/devtools/page/x",
            "ws://127.0.0.1:9222/devtools/page/x#frag",
            "ws://127.0.0.1:9222\\devtools",
        ] {
            assert!(validate_cdp_ws_url(bad).is_err(), "{bad:?}");
        }
        for ok in [
            "ws://[::1]:9222/devtools/page/x",
            "ws://LOCALHOST:9222/devtools/page/x",
        ] {
            assert!(validate_cdp_ws_url(ok).is_ok(), "{ok}");
        }
    }
}

#[cfg(test)]
mod wave16_tests {
    use super::*;
    use std::collections::VecDeque;

    struct Fixture {
        replies: VecDeque<Result<String, WebsiteTurnError>>,
        prompts: Vec<String>,
    }
    impl WebsiteTransport for Fixture {
        fn send_turn(
            &mut self,
            _site: &str,
            _conversation_id: &str,
            prompt: &str,
        ) -> Result<String, WebsiteTurnError> {
            self.prompts.push(prompt.to_string());
            self.replies
                .pop_front()
                .unwrap_or_else(|| Ok("fixture exhausted".into()))
        }
    }
    fn fixture(replies: Vec<Result<String, WebsiteTurnError>>) -> Fixture {
        Fixture { replies: replies.into(), prompts: Vec::new() }
    }

    #[test]
    fn wave16_ambiguous_composer_and_exact_fill_expressions() {
        let state = serde_json::json!({
            "url": "https://gemmaai.online/chat", "composerVisible": 2,
            "busyVisible": 0, "captchaFrame": false, "errorText": "", "banner": null,
        });
        assert_eq!(
            pre_dispatch_gate("gemma", &state),
            Some((AgentSiteStop::SiteError, "ambiguous-composer"))
        );
        // Fill/verify require the exact prompt, not a substring of
        // a larger value (duplicated prompt must not send).
        let map = maps::builtin_selector_map("gemma").unwrap();
        assert!(fill_expr(&map, "hi", false).contains("val.trim()===prompt.trim()"));
        assert!(verify_composer_expr(&map, "hi").contains("val.trim()===prompt.trim()"));
        // State read is bounded, send candidates are counted.
        let state = state_expr(&map);
        assert!(state.contains("assistantTextTruncated"));
        assert!(state.contains("slice(0,262144)"));
        let send = send_expr(&map);
        assert!(send.contains("summary.length<16"));
        assert!(send.contains("tiers[best].enabled>1"));
    }

    #[test]
    fn wave16_network_method_bounded_and_subdomain_refusal() {
        let events = vec![
            serde_json::json!({"method": "Network.requestWillBeSent", "params": {
                "requestId": "1", "request": {
                    "method": "POST\r\nInjected: x",
                    "url": "https://api.duck.ai/chat?token=secret"}}}),
            serde_json::json!({"method": "Network.responseReceived", "params": {
                "requestId": "1", "response": {
                    "status": 418, "url": "https://api.duck.ai/chat?token=secret"}}}),
        ];
        let net = network_evidence(&events, "https://duck.ai/");
        assert_eq!(net.len(), 1);
        assert_eq!(net[0].method, "OTHER", "hostile method never echoed");
        assert!(!net[0].url.contains("secret"));
        // Subdomain refusal counts only for a real POST.
        let post = vec![NetworkEvidence {
            method: "POST".into(),
            url: "https://api.duck.ai/chat".into(),
            status: 418,
        }];
        assert!(site_refusal(&post, "https://duck.ai/").is_some());
        let lookalike = vec![NetworkEvidence {
            method: "POST".into(),
            url: "https://duck.ai.evil.example/chat".into(),
            status: 418,
        }];
        assert!(site_refusal(&lookalike, "https://duck.ai/").is_none());
    }

    #[test]
    fn wave16_gateway_floods_and_duplicate_tools_refuse_before_transport() {
        let mut gw = WebsiteGateway::new();
        let mut fx = fixture(vec![]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        // 1025 messages: refused at parse, zero transport.
        let messages: Vec<serde_json::Value> = (0..1025)
            .map(|_| serde_json::json!({"role": "user", "content": "x"}))
            .collect();
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma", "messages": messages}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 400);
        // Duplicate tool names: ambiguous dispatch, refused.
        let tool = serde_json::json!({"type": "function", "function": {
            "name": "read_file", "parameters": {"type": "object", "properties": {}}}});
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "messages": [{"role": "user", "content": "hi"}],
                "tools": [tool.clone(), tool]}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 400);
        // Control characters in conversation id: refused.
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "messages": [{"role": "user", "content": "hi"}],
                "metadata": {"conversation_id": "a\r\nInjected: x"}}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 400);
        assert!(fx.prompts.is_empty(), "zero transport contact");
    }

    #[test]
    fn wave16_oversized_reply_blocks_never_truncates() {
        let mut gw = WebsiteGateway::new();
        let huge = "x".repeat(1_000_001);
        let mut fx = fixture(vec![Ok(huge)]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        let body = serde_json::json!({"model": "website:gemma",
            "messages": [{"role": "user", "content": "hi"}],
            "metadata": {"conversation_id": "wave16-huge"}});
        let resp = gw.handle("openai", &body, &mut fx, &mut events);
        assert_eq!(resp.status, 502);
        assert!(resp.body.contains("BROWSER_ANSWER_TOO_LARGE"), "{}", resp.body);
        // Automatic retry is blocked (dispatched outcome).
        let resp = gw.handle("openai", &body, &mut fx, &mut events);
        assert_eq!(resp.status, 409);
        assert_eq!(fx.prompts.len(), 1, "never resent automatically");
        // Monitor carries codes/lengths only, never reply text.
        assert!(events.iter().all(|e| !e.operation.contains("xxxx")));
    }

    #[test]
    fn wave16_session_registry_bounded_existing_sessions_kept() {
        let mut gw = WebsiteGateway::new();
        let mut fx = fixture(vec![]);
        let mut events: Vec<WebsiteMonitorEvent> = Vec::new();
        for i in 0..256 {
            let resp = gw.handle(
                "openai",
                &serde_json::json!({"model": "website:gemma",
                    "messages": [{"role": "user", "content": "hi"}],
                    "metadata": {"conversation_id": format!("c{i}")}}),
                &mut fx,
                &mut events,
            );
            assert_eq!(resp.status, 200, "session {i}");
        }
        assert_eq!(gw.session_count(), 256);
        let resp = gw.handle(
            "openai",
            &serde_json::json!({"model": "website:gemma",
                "messages": [{"role": "user", "content": "hi"}],
                "metadata": {"conversation_id": "one-too-many"}}),
            &mut fx,
            &mut events,
        );
        assert_eq!(resp.status, 429);
        assert!(resp.body.contains("BROWSER_SESSION_LIMIT"));
        assert_eq!(gw.session_count(), 256, "no eviction of live sessions");
    }

    #[test]
    fn wave16_chat_options_bounded() {
        let options = ChatOptions {
            composer_timeout: Duration::ZERO,
            reply_timeout: Duration::from_secs(999_999),
            ..Default::default()
        }
        .bounded();
        assert_eq!(options.composer_timeout, Duration::from_secs(5));
        assert_eq!(options.reply_timeout, Duration::from_secs(900));
    }
}
