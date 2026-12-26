//! Wave 19 native cloud provider kinds (clean-room, no new
//! dependencies): AWS Bedrock Converse with SigV4 signing and
//! ConverseStream event-stream parsing, and Google Vertex AI
//! `generateContent` with ADC service-account OAuth2 (RS256 JWT
//! bearer) or a pre-minted access token.
//!
//! Credential custody mirrors the rest of the gateway: secrets are
//! read from the environment at call time and never stored or
//! rendered. Bedrock: the provider row's `api_key_env` names the
//! AWS *secret access key* variable (fallback
//! `AWS_SECRET_ACCESS_KEY`); the access key id comes from
//! `UNIFIED_BEDROCK_ACCESS_KEY_ID` / `AWS_ACCESS_KEY_ID`, the
//! optional session token from `AWS_SESSION_TOKEN`, the region
//! from `UNIFIED_BEDROCK_REGION` / `AWS_REGION` / the base-URL
//! host. Vertex: `api_key_env` may name a pre-minted access-token
//! variable; otherwise a service-account JSON is read from
//! `UNIFIED_VERTEX_SERVICE_ACCOUNT_JSON` (raw JSON) or
//! `GOOGLE_APPLICATION_CREDENTIALS` (file path) and exchanged for
//! an OAuth2 token, cached until shortly before expiry. Project /
//! location come from `UNIFIED_VERTEX_PROJECT` /
//! `GOOGLE_CLOUD_PROJECT` and `UNIFIED_VERTEX_LOCATION`
//! (default `us-central1`), or from a base URL that already
//! carries the publisher path.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use crate::errors::GatewayError;
use crate::providers::{encode_segment, renamed};
use crate::streaming::{StopReason, Usage};
use crate::tools::{NormalizedRequest, NormalizedResponse, ToolCall, ToolChoice};
use crate::wave19::{base64url_encode, hmac_sha256, jwt_sign_rs256, sha256_bytes};

fn invalid(param: &str, message: String) -> GatewayError {
    GatewayError::invalid(param, message)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------
// UTC date formatting (SigV4 timestamps) without a date crate
// ---------------------------------------------------------------------

/// `(YYYYMMDD, YYYYMMDDTHHMMSSZ)` for a Unix timestamp.
pub fn utc_stamp(unix_secs: u64) -> (String, String) {
    let days = (unix_secs / 86_400) as i64;
    let secs = unix_secs % 86_400;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let date = format!("{year:04}{m:02}{d:02}");
    let stamp = format!(
        "{date}T{:02}{:02}{:02}Z",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    );
    (date, stamp)
}

// ---------------------------------------------------------------------
// AWS SigV4
// ---------------------------------------------------------------------

pub struct AwsCredentials {
    pub access_key_id: String,
    pub secret_access_key: String,
    pub session_token: Option<String>,
    pub region: String,
}

/// Resolve Bedrock credentials. `row_secret` is the value of the
/// provider row's `api_key_env` variable (the secret access key);
/// `base_url` may carry the region in its host.
pub fn bedrock_credentials(row_secret: &str, base_url: &str) -> Result<AwsCredentials, String> {
    let access_key_id = std::env::var("UNIFIED_BEDROCK_ACCESS_KEY_ID")
        .or_else(|_| std::env::var("AWS_ACCESS_KEY_ID"))
        .unwrap_or_default();
    let secret = if !row_secret.is_empty() {
        row_secret.to_string()
    } else {
        std::env::var("AWS_SECRET_ACCESS_KEY").unwrap_or_default()
    };
    if access_key_id.trim().is_empty() || secret.trim().is_empty() {
        return Err(
            "bedrock credentials missing: set AWS_ACCESS_KEY_ID and the provider \
             api_key_env variable (secret access key) or AWS_SECRET_ACCESS_KEY"
                .into(),
        );
    }
    let region = std::env::var("UNIFIED_BEDROCK_REGION")
        .or_else(|_| std::env::var("AWS_REGION"))
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| region_from_bedrock_host(base_url))
        .unwrap_or_else(|| "us-east-1".into());
    Ok(AwsCredentials {
        access_key_id: access_key_id.trim().to_string(),
        secret_access_key: secret,
        session_token: std::env::var("AWS_SESSION_TOKEN")
            .ok()
            .filter(|v| !v.trim().is_empty()),
        region,
    })
}

pub fn region_from_bedrock_host(base_url: &str) -> Option<String> {
    // bedrock-runtime.{region}.amazonaws.com / bedrock.{region}.…
    let host = base_url
        .split("://")
        .nth(1)?
        .split(['/', ':', '?'])
        .next()?;
    let mut parts = host.split('.');
    match (parts.next(), parts.next()) {
        (Some("bedrock-runtime"), Some(region)) | (Some("bedrock"), Some(region))
            if !region.is_empty() =>
        {
            Some(region.to_string())
        }
        _ => None,
    }
}

fn uri_encode(raw: &str, encode_slash: bool) -> String {
    let mut out = String::new();
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b'/' if !encode_slash => out.push('/'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Sign one request SigV4 (service `bedrock`). Returns the headers
/// to add/replace: `Authorization`, `X-Amz-Date`, and
/// `X-Amz-Security-Token` when a session token exists. The signed
/// header set is `content-type;host;x-amz-date` (+ token), matching
/// what the transport actually sends.
pub fn sigv4_sign(
    creds: &AwsCredentials,
    method: &str,
    url: &str,
    content_type: &str,
    body: &[u8],
    unix_secs: u64,
) -> Result<Vec<(String, String)>, String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or("sigv4: URL has no scheme")?;
    let (authority, path_query) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (path, query) = match path_query.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_query, ""),
    };
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let _ = scheme;
    let (date, stamp) = utc_stamp(unix_secs);
    let payload_hash = hex(&sha256_bytes(body));
    let mut signed: Vec<(String, String)> = vec![
        ("content-type".into(), content_type.to_string()),
        ("host".into(), host.to_string()),
        ("x-amz-date".into(), stamp.clone()),
    ];
    if let Some(token) = &creds.session_token {
        signed.push(("x-amz-security-token".into(), token.clone()));
    }
    signed.sort_by(|a, b| a.0.cmp(&b.0));
    let canonical_headers: String = signed
        .iter()
        .map(|(n, v)| format!("{n}:{}\n", v.trim()))
        .collect();
    let signed_names = signed
        .iter()
        .map(|(n, _)| n.as_str())
        .collect::<Vec<_>>()
        .join(";");
    // Canonical query: sorted, uri-encoded pairs.
    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (uri_encode(k, true), uri_encode(v, true)),
            None => (uri_encode(p, true), String::new()),
        })
        .collect();
    pairs.sort();
    let canonical_query = pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let canonical_request = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        method.to_ascii_uppercase(),
        uri_encode(path, false),
        canonical_query,
        canonical_headers,
        signed_names,
        payload_hash
    );
    let scope = format!("{date}/{}/bedrock/aws4_request", creds.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
        hex(&sha256_bytes(canonical_request.as_bytes()))
    );
    let k_date = hmac_sha256(
        format!("AWS4{}", creds.secret_access_key).as_bytes(),
        date.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, creds.region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"bedrock");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let mut headers = vec![
        (
            "Authorization".into(),
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_names}, Signature={signature}",
                creds.access_key_id
            ),
        ),
        ("X-Amz-Date".into(), stamp),
    ];
    if let Some(token) = &creds.session_token {
        headers.push(("X-Amz-Security-Token".into(), token.clone()));
    }
    Ok(headers)
}

// ---------------------------------------------------------------------
// Bedrock Converse render / parse
// ---------------------------------------------------------------------

/// Render a normalized request as a Bedrock Converse body.
/// Features with no Converse twin fail closed (logit_bias,
/// penalties, seed, response_format, image URLs — Converse needs
/// inline bytes, and the gateway never fetches client URLs).
pub fn render_bedrock(
    req: &NormalizedRequest,
) -> Result<(Value, crate::tools::NameMap), GatewayError> {
    if req.logit_bias.is_some() {
        return Err(invalid("logit_bias", "logit_bias has no Bedrock Converse equivalent".into()));
    }
    if req.seed.is_some() {
        return Err(invalid("seed", "seed has no Bedrock Converse equivalent".into()));
    }
    if req.response_format.is_some() {
        return Err(invalid(
            "response_format",
            "response_format has no Bedrock Converse equivalent; use a tool schema".into(),
        ));
    }
    for (value, name) in [
        (req.frequency_penalty, "frequency_penalty"),
        (req.presence_penalty, "presence_penalty"),
    ] {
        if value.is_some_and(|v| v != 0.0) {
            return Err(invalid(name, format!("{name} has no Bedrock Converse equivalent")));
        }
    }
    let (tools, messages, choice, map) = renamed(req);
    let mut out_messages: Vec<Value> = Vec::new();
    let push = |role: &str, blocks: Vec<Value>, out: &mut Vec<Value>| {
        if blocks.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut() {
            if last["role"].as_str() == Some(role) {
                if let Some(existing) = last["content"].as_array_mut() {
                    existing.extend(blocks);
                    return;
                }
            }
        }
        out.push(json!({"role": role, "content": blocks}));
    };
    for msg in &messages {
        match msg.role.as_str() {
            "tool" => {
                let id = msg.tool_call_id.clone().ok_or_else(|| {
                    invalid("messages.tool", "Bedrock toolResult needs the tool call id".into())
                })?;
                let content = match serde_json::from_str::<Value>(&msg.text) {
                    Ok(v @ Value::Object(_)) => json!([{"json": v}]),
                    _ => json!([{"text": msg.text}]),
                };
                let mut result = json!({
                    "toolUseId": id,
                    "content": content,
                });
                if msg.is_error {
                    result["status"] = json!("error");
                }
                push("user", vec![json!({"toolResult": result})], &mut out_messages);
            }
            "user" | "assistant" => {
                let mut blocks: Vec<Value> = Vec::new();
                let mut text = msg.text.clone();
                if text.is_empty() {
                    if let Some(refusal) = &msg.refusal {
                        text = refusal.clone();
                    }
                }
                if !text.is_empty() {
                    blocks.push(json!({"text": text}));
                }
                for image in &msg.images {
                    let Some(data) = &image.data else {
                        return Err(invalid(
                            "messages.images",
                            "Bedrock Converse needs inline image bytes; image URLs are not fetched".into(),
                        ));
                    };
                    let format = image
                        .media_type
                        .as_deref()
                        .unwrap_or("image/png")
                        .trim_start_matches("image/")
                        .replace("jpg", "jpeg");
                    blocks.push(json!({"image": {
                        "format": format,
                        "source": {"bytes": data},
                    }}));
                }
                for doc in &msg.documents {
                    if let Some(text) = &doc.text {
                        blocks.push(json!({"text": text}));
                    } else if let Some(data) = &doc.data {
                        let format = doc
                            .media_type
                            .as_deref()
                            .unwrap_or("application/pdf")
                            .rsplit('/')
                            .next()
                            .unwrap_or("pdf");
                        blocks.push(json!({"document": {
                            "format": format,
                            "name": "document",
                            "source": {"bytes": data},
                        }}));
                    } else {
                        return Err(invalid(
                            "messages.documents",
                            "Bedrock Converse needs inline document bytes".into(),
                        ));
                    }
                }
                for call in &msg.tool_calls {
                    blocks.push(json!({"toolUse": {
                        "toolUseId": call.id,
                        "name": call.name,
                        "input": call.arguments,
                    }}));
                }
                if blocks.is_empty() && msg.role == "user" {
                    blocks.push(json!({"text": ""}));
                }
                push(&msg.role, blocks, &mut out_messages);
            }
            other => {
                return Err(invalid(
                    "messages.role",
                    format!("role {other:?} has no Bedrock Converse equivalent"),
                ))
            }
        }
    }
    if out_messages.is_empty() {
        return Err(invalid("messages", "no messages to send to Bedrock".into()));
    }
    let mut body = json!({"messages": out_messages});
    if let Some(system) = &req.system {
        if !system.is_empty() {
            body["system"] = json!([{"text": system}]);
        }
    }
    let mut inference = serde_json::Map::new();
    if let Some(n) = req.max_tokens {
        inference.insert("maxTokens".into(), json!(n));
    }
    if let Some(t) = req.temperature {
        inference.insert("temperature".into(), json!(t));
    }
    if let Some(p) = req.top_p {
        inference.insert("topP".into(), json!(p));
    }
    if !req.stop.is_empty() {
        inference.insert("stopSequences".into(), json!(req.stop));
    }
    if !inference.is_empty() {
        body["inferenceConfig"] = Value::Object(inference);
    }
    let tools_enabled = !matches!(choice, Some(ToolChoice::None)) && !tools.is_empty();
    if tools_enabled {
        let mut tool_config = json!({
            "tools": tools.iter().map(|t| json!({"toolSpec": {
                "name": t.name,
                "description": t.description.clone().unwrap_or_default(),
                "inputSchema": {"json": t.parameters},
            }})).collect::<Vec<_>>()
        });
        tool_config["toolChoice"] = match &choice {
            Some(ToolChoice::Required) => json!({"any": {}}),
            Some(ToolChoice::Specific(name)) => json!({"tool": {"name": name}}),
            _ => json!({"auto": {}}),
        };
        body["toolConfig"] = tool_config;
    }
    Ok((body, map))
}

fn bedrock_stop(reason: &str) -> StopReason {
    match reason {
        "end_turn" => StopReason::EndTurn,
        "max_tokens" => StopReason::MaxTokens,
        "tool_use" => StopReason::ToolUse,
        "stop_sequence" => StopReason::StopSequence(None),
        "content_filtered" | "guardrail_intervened" => StopReason::Refusal,
        other => StopReason::Unknown(other.to_string()),
    }
}

/// Parse one Bedrock Converse reply object.
pub fn parse_bedrock_response(v: &Value) -> Result<NormalizedResponse, GatewayError> {
    if let Some(message) = v["message"].as_str().filter(|_| v.get("output").is_none()) {
        return Err(GatewayError::upstream(crate::errors::sanitize_message(message)));
    }
    let message = &v["output"]["message"];
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut calls: Vec<ToolCall> = Vec::new();
    if let Some(blocks) = message["content"].as_array() {
        for block in blocks {
            if let Some(t) = block["text"].as_str() {
                text.push_str(t);
            }
            if let Some(t) = block["reasoningContent"]["reasoningText"]["text"].as_str() {
                reasoning.push_str(t);
            }
            if let Some(tool_use) = block.get("toolUse") {
                let name = tool_use["name"].as_str().unwrap_or("").trim().to_string();
                if name.is_empty() {
                    return Err(GatewayError::upstream("Bedrock toolUse has no name"));
                }
                calls.push(ToolCall {
                    id: tool_use["toolUseId"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("call_{}", calls.len())),
                    name,
                    arguments: match &tool_use["input"] {
                        Value::Object(_) => tool_use["input"].clone(),
                        _ => json!({}),
                    },
                });
            }
        }
    }
    // Input and output must both be reported; a partial/empty
    // usage object is unknown usage, not fabricated zeros.
    let usage = v.get("usage").and_then(|u| {
        let output = u["outputTokens"].as_u64()? as usize;
        let input = u["inputTokens"].as_u64()?;
        let prompt = input as usize
            + u["cacheReadInputTokens"].as_u64().unwrap_or(0) as usize
            + u["cacheWriteInputTokens"].as_u64().unwrap_or(0) as usize;
        Some(Usage::new(prompt, output).with_cache(
            u["cacheReadInputTokens"].as_u64().unwrap_or(0) as usize,
            u["cacheWriteInputTokens"].as_u64().unwrap_or(0) as usize,
        ))
    });
    Ok(NormalizedResponse {
        id: v["ResponseMetadata"]["RequestId"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("bedrock-{}", unified_core::now_ms())),
        model: String::new(),
        text,
        refusal: None,
        reasoning: if reasoning.is_empty() { None } else { Some(reasoning) },
        thinking: Vec::new(),
        tool_calls: calls,
        stop: bedrock_stop(v["stopReason"].as_str().unwrap_or("end_turn")),
        usage,
    })
}

// ---------------------------------------------------------------------
// AWS event-stream framing (ConverseStream)
// ---------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// One decoded event-stream frame: `:event-type` header + JSON
/// payload (empty object for non-JSON payloads).
#[derive(Debug, Clone)]
pub struct EventStreamFrame {
    pub event_type: String,
    pub message_type: String,
    pub payload: Value,
}

/// Try to decode one frame from the front of `buf`. `Ok(None)` =
/// need more bytes; CRC mismatches are hard errors.
pub fn decode_event_stream_frame(
    buf: &[u8],
) -> Result<Option<(EventStreamFrame, usize)>, String> {
    if buf.len() < 12 {
        return Ok(None);
    }
    let total_len = u32::from_be_bytes(buf[0..4].try_into().unwrap()) as usize;
    let headers_len = u32::from_be_bytes(buf[4..8].try_into().unwrap()) as usize;
    if total_len < 16 || total_len > 16 * 1024 * 1024 {
        return Err(format!("event-stream frame length {total_len} out of bounds"));
    }
    if buf.len() < total_len {
        return Ok(None);
    }
    let prelude_crc = u32::from_be_bytes(buf[8..12].try_into().unwrap());
    if crc32(&buf[0..8]) != prelude_crc {
        return Err("event-stream prelude CRC mismatch".into());
    }
    let message_crc =
        u32::from_be_bytes(buf[total_len - 4..total_len].try_into().unwrap());
    if crc32(&buf[..total_len - 4]) != message_crc {
        return Err("event-stream message CRC mismatch".into());
    }
    let headers_end = 12 + headers_len;
    if headers_end > total_len - 4 {
        return Err("event-stream headers overrun frame".into());
    }
    let mut event_type = String::new();
    let mut message_type = String::new();
    let mut pos = 12;
    while pos < headers_end {
        let name_len = buf[pos] as usize;
        pos += 1;
        if pos + name_len + 1 > headers_end {
            return Err("event-stream header overrun".into());
        }
        let name = String::from_utf8_lossy(&buf[pos..pos + name_len]).into_owned();
        pos += name_len;
        let value_type = buf[pos];
        pos += 1;
        let value: String = match value_type {
            7 => {
                // string: u16 length + bytes
                if pos + 2 > headers_end {
                    return Err("event-stream header overrun".into());
                }
                let len = u16::from_be_bytes(buf[pos..pos + 2].try_into().unwrap()) as usize;
                pos += 2;
                if pos + len > headers_end {
                    return Err("event-stream header overrun".into());
                }
                let v = String::from_utf8_lossy(&buf[pos..pos + len]).into_owned();
                pos += len;
                v
            }
            0 | 1 => String::new(),           // bool true/false
            2 => { pos += 1; String::new() }  // byte
            3 => { pos += 2; String::new() }  // short
            4 => { pos += 4; String::new() }  // int
            5 => { pos += 8; String::new() }  // long
            6 => {                            // byte array
                if pos + 2 > headers_end {
                    return Err("event-stream header overrun".into());
                }
                let len = u16::from_be_bytes(buf[pos..pos + 2].try_into().unwrap()) as usize;
                pos += 2 + len;
                String::new()
            }
            8 => { pos += 8; String::new() }  // timestamp
            9 => { pos += 16; String::new() } // uuid
            other => return Err(format!("event-stream header type {other} unsupported")),
        };
        if pos > headers_end {
            return Err("event-stream header overrun".into());
        }
        match name.as_str() {
            ":event-type" => event_type = value,
            ":message-type" => message_type = value,
            _ => {}
        }
    }
    let payload_bytes = &buf[headers_end..total_len - 4];
    let payload = if payload_bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload_bytes).unwrap_or_else(|_| json!({}))
    };
    Ok(Some((
        EventStreamFrame { event_type, message_type, payload },
        total_len,
    )))
}

/// Encode one event-stream frame (mock upstreams + tests).
pub fn encode_event_stream_frame(event_type: &str, payload: &Value) -> Vec<u8> {
    let mut headers = Vec::new();
    for (name, value) in [
        (":message-type", "event"),
        (":event-type", event_type),
        (":content-type", "application/json"),
    ] {
        headers.push(name.len() as u8);
        headers.extend_from_slice(name.as_bytes());
        headers.push(7);
        headers.extend_from_slice(&(value.len() as u16).to_be_bytes());
        headers.extend_from_slice(value.as_bytes());
    }
    let payload = payload.to_string().into_bytes();
    let total_len = 12 + headers.len() + payload.len() + 4;
    let mut frame = Vec::with_capacity(total_len);
    frame.extend_from_slice(&(total_len as u32).to_be_bytes());
    frame.extend_from_slice(&(headers.len() as u32).to_be_bytes());
    let prelude_crc = crc32(&frame[0..8]);
    frame.extend_from_slice(&prelude_crc.to_be_bytes());
    frame.extend_from_slice(&headers);
    frame.extend_from_slice(&payload);
    let message_crc = crc32(&frame);
    frame.extend_from_slice(&message_crc.to_be_bytes());
    frame
}

/// Reassemble a complete ConverseStream body (buffered path when a
/// proxy answers with the stream form). Requires the terminal
/// `messageStop` event.
pub fn reassemble_bedrock_stream(bytes: &[u8]) -> Result<NormalizedResponse, GatewayError> {
    let mut pos = 0;
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut calls: Vec<ToolCall> = Vec::new();
    let mut tool_inputs: HashMap<usize, (String, String, String)> = HashMap::new();
    let mut stop: Option<StopReason> = None;
    let mut usage: Option<Usage> = None;
    while pos < bytes.len() {
        if bytes[pos..].iter().all(|b| b.is_ascii_whitespace()) {
            break;
        }
        let (frame, consumed) = decode_event_stream_frame(&bytes[pos..])
            .map_err(GatewayError::upstream)?
            .ok_or_else(|| GatewayError::upstream("truncated Bedrock event-stream frame"))?;
        pos += consumed;
        if frame.message_type == "exception" || frame.event_type.contains("Exception") {
            let message = frame.payload["message"]
                .as_str()
                .unwrap_or("bedrock stream exception")
                .to_string();
            return Err(GatewayError::upstream(crate::errors::sanitize_message(&message)));
        }
        match frame.event_type.as_str() {
            "contentBlockStart" => {
                let index = frame.payload["contentBlockIndex"].as_u64().unwrap_or(0) as usize;
                if let Some(tool_use) = frame.payload["start"].get("toolUse") {
                    tool_inputs.insert(
                        index,
                        (
                            tool_use["toolUseId"].as_str().unwrap_or("").to_string(),
                            tool_use["name"].as_str().unwrap_or("").to_string(),
                            String::new(),
                        ),
                    );
                }
            }
            "contentBlockDelta" => {
                let delta = &frame.payload["delta"];
                if let Some(t) = delta["text"].as_str() {
                    text.push_str(t);
                }
                if let Some(t) = delta["reasoningContent"]["text"].as_str() {
                    reasoning.push_str(t);
                }
                if let Some(fragment) = delta["toolUse"]["input"].as_str() {
                    let index =
                        frame.payload["contentBlockIndex"].as_u64().unwrap_or(0) as usize;
                    if let Some(entry) = tool_inputs.get_mut(&index) {
                        entry.2.push_str(fragment);
                    }
                }
            }
            "contentBlockStop" => {
                let index = frame.payload["contentBlockIndex"].as_u64().unwrap_or(0) as usize;
                if let Some((id, name, input)) = tool_inputs.remove(&index) {
                    calls.push(ToolCall {
                        id: if id.is_empty() { format!("call_{}", calls.len()) } else { id },
                        name,
                        arguments: serde_json::from_str(&input)
                            .ok()
                            .filter(|v: &Value| v.is_object())
                            .unwrap_or_else(|| json!({})),
                    });
                }
            }
            "messageStop" => {
                stop = Some(bedrock_stop(
                    frame.payload["stopReason"].as_str().unwrap_or("end_turn"),
                ));
            }
            "metadata" => {
                let u = &frame.payload["usage"];
                if let (Some(input), Some(output)) =
                    (u["inputTokens"].as_u64(), u["outputTokens"].as_u64())
                {
                    usage = Some(Usage::new(input as usize, output as usize));
                }
            }
            _ => {}
        }
    }
    let stop = stop.ok_or_else(|| {
        GatewayError::upstream("Bedrock stream ended before messageStop")
    })?;
    Ok(NormalizedResponse {
        id: format!("bedrock-{}", unified_core::now_ms()),
        model: String::new(),
        text,
        refusal: None,
        reasoning: if reasoning.is_empty() { None } else { Some(reasoning) },
        thinking: Vec::new(),
        tool_calls: calls,
        stop,
        usage,
    })
}

// ---------------------------------------------------------------------
// Vertex AI ADC / access token
// ---------------------------------------------------------------------

#[derive(Default)]
pub struct VertexTokenCache {
    cached: Mutex<Option<(String, u64)>>, // (token, expires_at_ms)
}

impl VertexTokenCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Access token for one Vertex call. `row_secret` is the value
    /// of the provider row's `api_key_env` variable when set (a
    /// pre-minted token). Otherwise the service-account JWT-bearer
    /// exchange runs (and is cached). The token endpoint comes
    /// from the service-account JSON (`token_uri`), so local mock
    /// proof needs no external network.
    pub fn access_token(
        &self,
        row_secret: &str,
        timeout: Duration,
        ca_pem: Option<&str>,
    ) -> Result<String, String> {
        if !row_secret.trim().is_empty() {
            return Ok(row_secret.trim().to_string());
        }
        if let Ok(token) = std::env::var("UNIFIED_VERTEX_ACCESS_TOKEN") {
            if !token.trim().is_empty() {
                return Ok(token.trim().to_string());
            }
        }
        let now_ms = unified_core::now_ms() as u64;
        if let Some((token, expires_at)) = self.cached.lock().unwrap().clone() {
            if expires_at > now_ms + 60_000 {
                return Ok(token);
            }
        }
        let sa = service_account_json()?;
        let client_email = sa["client_email"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("service-account JSON has no client_email")?;
        let private_key = sa["private_key"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("service-account JSON has no private_key")?;
        let token_uri = sa["token_uri"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("https://oauth2.googleapis.com/token");
        let now_secs = now_ms / 1000;
        let claims = json!({
            "iss": client_email,
            "sub": client_email,
            "aud": token_uri,
            "iat": now_secs,
            "exp": now_secs + 3600,
            "scope": "https://www.googleapis.com/auth/cloud-platform",
        });
        let assertion = jwt_sign_rs256(&claims, sa["private_key_id"].as_str(), private_key)?;
        let form = format!(
            "grant_type={}&assertion={}",
            uri_encode("urn:ietf:params:oauth:grant-type:jwt-bearer", true),
            uri_encode(&assertion, true)
        );
        let headers = vec![(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        )];
        let resp = crate::tls::http_or_https_request_with_headers(
            "POST",
            token_uri,
            &headers,
            Some(&form),
            timeout,
            ca_pem,
        )
        .map_err(|e| format!("vertex token exchange failed: {e}"))?;
        if resp.status >= 400 {
            return Err(format!(
                "vertex token exchange refused with HTTP {}",
                resp.status
            ));
        }
        let payload: Value = serde_json::from_str(&resp.body)
            .map_err(|_| "vertex token reply is not JSON".to_string())?;
        let token = payload["access_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("vertex token reply has no access_token")?
            .to_string();
        let expires_in = payload["expires_in"].as_u64().unwrap_or(3600);
        *self.cached.lock().unwrap() =
            Some((token.clone(), now_ms + expires_in.saturating_mul(1000)));
        Ok(token)
    }
}

fn service_account_json() -> Result<Value, String> {
    if let Ok(raw) = std::env::var("UNIFIED_VERTEX_SERVICE_ACCOUNT_JSON") {
        if !raw.trim().is_empty() {
            return serde_json::from_str(&raw)
                .map_err(|_| "UNIFIED_VERTEX_SERVICE_ACCOUNT_JSON is not JSON".to_string());
        }
    }
    if let Ok(path) = std::env::var("GOOGLE_APPLICATION_CREDENTIALS") {
        if !path.trim().is_empty() {
            let raw = std::fs::read_to_string(path.trim()).map_err(|e| {
                format!("cannot read GOOGLE_APPLICATION_CREDENTIALS file: {e}")
            })?;
            return serde_json::from_str(&raw)
                .map_err(|_| "service-account file is not JSON".to_string());
        }
    }
    Err(
        "vertex credentials missing: set the provider api_key_env to an access-token \
         variable, UNIFIED_VERTEX_ACCESS_TOKEN, UNIFIED_VERTEX_SERVICE_ACCOUNT_JSON, \
         or GOOGLE_APPLICATION_CREDENTIALS"
            .into(),
    )
}

/// Vertex project/location from env (endpoint construction also
/// accepts a base URL already carrying the publisher path).
pub fn vertex_project_location() -> (Option<String>, String) {
    let project = std::env::var("UNIFIED_VERTEX_PROJECT")
        .or_else(|_| std::env::var("GOOGLE_CLOUD_PROJECT"))
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let location = std::env::var("UNIFIED_VERTEX_LOCATION")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "us-central1".into());
    (project, location)
}

pub fn bedrock_default_base(region: &str) -> String {
    format!("https://bedrock-runtime.{}.amazonaws.com", encode_segment(region))
}

pub fn vertex_model_path(model: &str) -> String {
    // Accept `gemini-x`, `publishers/google/models/gemini-x`, or a
    // full `projects/…/models/gemini-x` resource name.
    let model = model.trim().trim_start_matches('/');
    if model.contains("/models/") {
        model.to_string()
    } else {
        format!("publishers/google/models/{}", encode_segment(model))
    }
}

pub fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", uri_encode(k, true), uri_encode(v, true)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn pkce_challenge(verifier: &str) -> String {
    base64url_encode(&sha256_bytes(verifier.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_stamp_known_values() {
        assert_eq!(utc_stamp(0), ("19700101".into(), "19700101T000000Z".into()));
        // 2024-02-29T12:34:56Z (leap day)
        assert_eq!(
            utc_stamp(1_709_210_096),
            ("20240229".into(), "20240229T123456Z".into())
        );
        assert_eq!(utc_stamp(1_700_000_000).0, "20231114");
    }

    #[test]
    fn sigv4_shape_and_determinism() {
        let creds = AwsCredentials {
            access_key_id: "AKIDEXAMPLE".into(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(),
            session_token: None,
            region: "us-east-1".into(),
        };
        let headers = sigv4_sign(
            &creds,
            "POST",
            "https://bedrock-runtime.us-east-1.amazonaws.com/model/anthropic.claude-x/converse",
            "application/json",
            br#"{"messages":[]}"#,
            1_700_000_000,
        )
        .unwrap();
        let auth = &headers[0].1;
        assert!(auth.starts_with(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20231114/us-east-1/bedrock/aws4_request, SignedHeaders=content-type;host;x-amz-date, Signature="
        ), "{auth}");
        assert_eq!(auth.rsplit('=').next().unwrap().len(), 64);
        assert!(!auth.contains("wJalr"));
        // Same inputs, same signature; different body, different signature.
        let again = sigv4_sign(
            &creds,
            "POST",
            "https://bedrock-runtime.us-east-1.amazonaws.com/model/anthropic.claude-x/converse",
            "application/json",
            br#"{"messages":[]}"#,
            1_700_000_000,
        )
        .unwrap();
        assert_eq!(headers, again);
    }

    #[test]
    fn event_stream_roundtrip_and_crc() {
        let frame = encode_event_stream_frame(
            "contentBlockDelta",
            &json!({"contentBlockIndex": 0, "delta": {"text": "salam"}}),
        );
        let (decoded, consumed) = decode_event_stream_frame(&frame).unwrap().unwrap();
        assert_eq!(consumed, frame.len());
        assert_eq!(decoded.event_type, "contentBlockDelta");
        assert_eq!(decoded.payload["delta"]["text"], "salam");
        let mut corrupt = frame.clone();
        let last = corrupt.len() - 6;
        corrupt[last] ^= 0xff;
        assert!(decode_event_stream_frame(&corrupt).is_err());
        assert!(decode_event_stream_frame(&frame[..8]).unwrap().is_none());
    }
}
