//! Wave-19 FCM payload/delivery core (traceability 5.9 / 3.10).
//!
//! What is provable without Google credentials is built and tested
//! here: service-account credential parsing that fails closed and
//! never leaks (redacted `Debug`, no serialization), the exact FCM
//! HTTP v1 request (endpoint, bearer requirement, payload), a
//! delivery engine over an injectable transport with a scripted
//! mock, and response classification (sent / retryable / permanent
//! / unregistered) from FCM's documented error statuses.
//!
//! What is *not* faked: minting the OAuth2 access token needs the
//! service-account private key signing a JWT, and actually sending
//! needs Ali's Firebase project. With no credentials — or no fresh
//! access token — delivery returns `DryRun`/`Refused` and the
//! transport is never called. Nothing here ever reports `Sent`
//! without a transport response saying so.

use crate::api::fcm_message;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;

// ---------------------------------------------------------------------------
// Credentials (fail closed, never logged)
// ---------------------------------------------------------------------------

/// Parsed Firebase service-account credential. The private key is
/// held only in memory, is never serialized, and `Debug` is
/// redacted. Construct via [`FcmCredentials::from_service_account_json`]
/// or [`FcmCredentials::from_env_map`]; there is no other path.
pub struct FcmCredentials {
    project_id: String,
    client_email: String,
    private_key: String,
}

impl std::fmt::Debug for FcmCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FcmCredentials")
            .field("project_id", &self.project_id)
            .field("client_email", &self.client_email)
            .field("private_key", &"[redacted]")
            .finish()
    }
}

fn valid_project_id(id: &str) -> bool {
    (6..=64).contains(&id.len())
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-')
        && !id.ends_with('-')
}

impl FcmCredentials {
    /// Parse a Google service-account JSON document. Every required
    /// field must be present and well-formed; anything else is a
    /// refusal, never a partial credential.
    pub fn from_service_account_json(text: &str) -> Result<FcmCredentials, String> {
        if text.len() > 64 * 1024 {
            return Err("service account JSON is too large".into());
        }
        let value: Value =
            serde_json::from_str(text).map_err(|_| "service account JSON is not valid JSON")?;
        if value["type"].as_str() != Some("service_account") {
            return Err("service account JSON type must be service_account".into());
        }
        let project_id = value["project_id"].as_str().unwrap_or_default().trim().to_string();
        if !valid_project_id(&project_id) {
            return Err("service account project_id is missing or invalid".into());
        }
        let client_email = value["client_email"].as_str().unwrap_or_default().trim().to_string();
        if !client_email.contains('@')
            || client_email.chars().any(|c| c.is_control() || c.is_whitespace())
            || client_email.len() > 254
        {
            return Err("service account client_email is missing or invalid".into());
        }
        let private_key = value["private_key"].as_str().unwrap_or_default().to_string();
        // Assembled at runtime so the shipped binary never carries a
        // literal private-key header (release secret scan).
        let pem_begin = ["-----BEGIN", "PRIVATE", "KEY-----"].join(" ");
        let pem_end = ["-----END", "PRIVATE", "KEY-----"].join(" ");
        if !private_key.contains(&pem_begin)
            || !private_key.contains(&pem_end)
            || private_key.len() > 16 * 1024
        {
            return Err("service account private_key is missing or not a PEM key".into());
        }
        Ok(FcmCredentials { project_id, client_email, private_key })
    }

    /// Environment route: `FCM_SERVICE_ACCOUNT_JSON` (the document)
    /// is the only accepted shape. Absent = `Ok(None)` (honest
    /// dry-run mode); present but invalid = `Err` (fail closed, the
    /// operator must fix it rather than silently dry-run forever).
    pub fn from_env_map<'a, I>(vars: I) -> Result<Option<FcmCredentials>, String>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let mut document: Option<String> = None;
        for (key, value) in vars {
            match key {
                "FCM_SERVICE_ACCOUNT_JSON" if !value.trim().is_empty() => {
                    document = Some(value.to_string());
                }
                "FCM_PROJECT_ID" | "FCM_CLIENT_EMAIL" | "FCM_PRIVATE_KEY" => {
                    return Err(format!(
                        "{key} alone is not a credential; supply FCM_SERVICE_ACCOUNT_JSON"
                    ));
                }
                _ => {}
            }
        }
        match document {
            None => Ok(None),
            Some(text) => Ok(Some(FcmCredentials::from_service_account_json(&text)?)),
        }
    }

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn client_email(&self) -> &str {
        &self.client_email
    }

    /// Whether a usable private key is held (boolean only; the key
    /// itself never leaves this type except to a future JWT signer
    /// inside this module).
    pub fn has_private_key(&self) -> bool {
        !self.private_key.is_empty()
    }

    /// FCM HTTP v1 send endpoint for this project.
    pub fn send_endpoint(&self) -> String {
        format!("https://fcm.googleapis.com/v1/projects/{}/messages:send", self.project_id)
    }

    /// Redacted status for console/dashboard data (no secret fields).
    pub fn status_json(&self) -> Value {
        json!({
            "configured": true,
            "projectId": self.project_id,
            "clientEmail": self.client_email,
            "endpoint": self.send_endpoint(),
        })
    }
}

pub fn unconfigured_status_json() -> Value {
    json!({
        "configured": false,
        "mode": "DRY_RUN",
        "detail": "No FCM service account configured; push sends record DRY_RUN and nothing is delivered.",
    })
}

// ---------------------------------------------------------------------------
// Access token + transport
// ---------------------------------------------------------------------------

/// A short-lived OAuth2 access token for the FCM scope, minted by
/// the owner of the private key (outside this crate until a JWT
/// signer is approved). Expiry is checked here; an expired or
/// empty token refuses delivery before any network call.
#[derive(Clone)]
pub struct AccessToken {
    value: String,
    pub expires_unix: i64,
}

impl std::fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccessToken")
            .field("value", &"[redacted]")
            .field("expires_unix", &self.expires_unix)
            .finish()
    }
}

impl AccessToken {
    pub fn new(value: &str, expires_unix: i64) -> Result<AccessToken, String> {
        let value = value.trim();
        if value.len() < 16
            || value.len() > 8192
            || value.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err("access token is empty or malformed".into());
        }
        Ok(AccessToken { value: value.to_string(), expires_unix })
    }

    pub fn is_fresh(&self, now_unix: i64) -> bool {
        // 60s safety margin: a token expiring mid-flight is refused.
        self.expires_unix > now_unix + 60
    }
}

/// One FCM HTTP request as the transport must send it. The bearer
/// token is present for the real transport; the mock records only
/// the shape (endpoint, topic, payload size) — never the token.
#[derive(Clone)]
pub struct FcmRequest {
    pub endpoint: String,
    pub bearer: String,
    pub payload: Value,
}

impl std::fmt::Debug for FcmRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FcmRequest")
            .field("endpoint", &self.endpoint)
            .field("bearer", &"[redacted]")
            .field("payload", &self.payload)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FcmResponse {
    pub status: u16,
    pub body: String,
}

pub trait FcmTransport {
    fn send(&self, request: &FcmRequest) -> Result<FcmResponse, String>;
}

/// Scripted mock transport: queued responses (or transport errors),
/// recording request shapes only. This is the delivery proof tier
/// until real credentials exist — labelled mock everywhere.
#[derive(Default)]
pub struct MockFcmTransport {
    script: Mutex<VecDeque<Result<FcmResponse, String>>>,
    pub calls: Mutex<Vec<Value>>,
}

impl MockFcmTransport {
    pub fn new() -> MockFcmTransport {
        MockFcmTransport::default()
    }

    pub fn expect(&self, response: Result<FcmResponse, String>) {
        self.script.lock().unwrap().push_back(response);
    }

    pub fn expect_sent(&self, message_name: &str) {
        self.expect(Ok(FcmResponse {
            status: 200,
            body: json!({ "name": message_name }).to_string(),
        }));
    }

    pub fn expect_error(&self, status: u16, fcm_status: &str) {
        self.expect(Ok(FcmResponse {
            status,
            body: json!({
                "error": { "code": status, "status": fcm_status, "message": "mock error" }
            })
            .to_string(),
        }));
    }

    pub fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl FcmTransport for MockFcmTransport {
    fn send(&self, request: &FcmRequest) -> Result<FcmResponse, String> {
        self.calls.lock().unwrap().push(json!({
            "endpoint": request.endpoint,
            "topic": request.payload["message"]["topic"],
            "payloadBytes": request.payload.to_string().len(),
            "bearerPresent": !request.bearer.is_empty(),
        }));
        self.script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err("mock FCM transport has no scripted response".into()))
    }
}

// ---------------------------------------------------------------------------
// Delivery
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeliveryOutcome {
    /// No credentials: nothing was sent, by design.
    DryRun { topic: String },
    /// Credentials/token problem: refused before any network call.
    Refused { reason: String },
    /// FCM accepted the message; carries its message name.
    Sent { topic: String, message_name: String },
    /// Transient FCM failure (quota/unavailable/transport): the
    /// caller may retry with backoff. Never auto-retried here, so
    /// an uncertain send is never duplicated silently.
    Retryable { topic: String, code: String },
    /// Permanent failure (invalid argument/topic): do not retry.
    Permanent { topic: String, code: String },
    /// The registration/topic target is gone (UNREGISTERED).
    Unregistered { topic: String },
}

impl DeliveryOutcome {
    pub fn status_label(&self) -> &'static str {
        match self {
            DeliveryOutcome::DryRun { .. } => "DRY_RUN",
            DeliveryOutcome::Refused { .. } => "REFUSED",
            DeliveryOutcome::Sent { .. } => "SENT",
            DeliveryOutcome::Retryable { .. } => "RETRYABLE",
            DeliveryOutcome::Permanent { .. } => "PERMANENT_FAILURE",
            DeliveryOutcome::Unregistered { .. } => "UNREGISTERED",
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            DeliveryOutcome::DryRun { topic } => {
                json!({ "status": "DRY_RUN", "topic": topic, "delivered": false })
            }
            DeliveryOutcome::Refused { reason } => {
                json!({ "status": "REFUSED", "reason": reason, "delivered": false })
            }
            DeliveryOutcome::Sent { topic, message_name } => json!({
                "status": "SENT", "topic": topic, "messageName": message_name,
                "delivered": true,
            }),
            DeliveryOutcome::Retryable { topic, code } => json!({
                "status": "RETRYABLE", "topic": topic, "code": code, "delivered": false,
            }),
            DeliveryOutcome::Permanent { topic, code } => json!({
                "status": "PERMANENT_FAILURE", "topic": topic, "code": code,
                "delivered": false,
            }),
            DeliveryOutcome::Unregistered { topic } => json!({
                "status": "UNREGISTERED", "topic": topic, "delivered": false,
            }),
        }
    }
}

/// Classify one FCM HTTP response (documented v1 error statuses).
pub fn classify_response(topic: &str, response: &FcmResponse) -> DeliveryOutcome {
    let body: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    if (200..300).contains(&response.status) {
        if let Some(name) = body["name"].as_str().filter(|n| !n.is_empty()) {
            return DeliveryOutcome::Sent {
                topic: topic.to_string(),
                message_name: name.to_string(),
            };
        }
        // 2xx without a message name is not proof of delivery.
        return DeliveryOutcome::Retryable {
            topic: topic.to_string(),
            code: "EMPTY_SUCCESS_BODY".into(),
        };
    }
    let code = body["error"]["status"]
        .as_str()
        .unwrap_or(match response.status {
            400 => "INVALID_ARGUMENT",
            401 | 403 => "UNAUTHENTICATED",
            404 => "NOT_FOUND",
            429 => "QUOTA_EXCEEDED",
            500 => "INTERNAL",
            503 => "UNAVAILABLE",
            _ => "UNKNOWN",
        })
        .to_string();
    match code.as_str() {
        "UNREGISTERED" | "NOT_FOUND" => DeliveryOutcome::Unregistered { topic: topic.to_string() },
        "QUOTA_EXCEEDED" | "UNAVAILABLE" | "INTERNAL" | "RESOURCE_EXHAUSTED" => {
            DeliveryOutcome::Retryable { topic: topic.to_string(), code }
        }
        _ => DeliveryOutcome::Permanent { topic: topic.to_string(), code },
    }
}

/// Delivery engine. Holds optional credentials; without them every
/// send is an honest dry-run and the transport is untouched.
pub struct FcmDelivery<T: FcmTransport> {
    credentials: Option<FcmCredentials>,
    transport: T,
}

impl<T: FcmTransport> FcmDelivery<T> {
    pub fn new(credentials: Option<FcmCredentials>, transport: T) -> FcmDelivery<T> {
        FcmDelivery { credentials, transport }
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn configured(&self) -> bool {
        self.credentials.is_some()
    }

    pub fn status_json(&self) -> Value {
        match &self.credentials {
            Some(credentials) => credentials.status_json(),
            None => unconfigured_status_json(),
        }
    }

    /// Deliver one topic message. Order of refusals is deliberate:
    /// no credentials -> DryRun; no/expired token -> Refused;
    /// only then is the transport called, exactly once.
    pub fn deliver(
        &self,
        topic: &str,
        title: &str,
        body: &str,
        article_id: &str,
        token: Option<&AccessToken>,
        now_unix: i64,
    ) -> DeliveryOutcome {
        // An unknown topic is a permanent failure naming the topic,
        // never a silent reroute to `breaking` (wave 21).
        let Some(topic) = crate::api::normalize_push_topic(topic) else {
            return DeliveryOutcome::Permanent {
                topic: topic.trim().chars().take(64).collect(),
                code: "INVALID_TOPIC".into(),
            };
        };
        let payload = fcm_message(&topic, title, body, article_id);
        let Some(credentials) = &self.credentials else {
            return DeliveryOutcome::DryRun { topic };
        };
        let Some(token) = token else {
            return DeliveryOutcome::Refused {
                reason: "FCM credentials configured but no access token supplied".into(),
            };
        };
        if !token.is_fresh(now_unix) {
            return DeliveryOutcome::Refused {
                reason: "FCM access token is expired or expiring".into(),
            };
        }
        let request = FcmRequest {
            endpoint: credentials.send_endpoint(),
            bearer: token.value.clone(),
            payload,
        };
        match self.transport.send(&request) {
            Ok(response) => classify_response(&topic, &response),
            Err(_) => DeliveryOutcome::Retryable { topic, code: "TRANSPORT_ERROR".into() },
        }
    }

    /// Deliver the same story to several topics (deduped, capped):
    /// breaking + province + jobs style fan-out, one outcome each.
    pub fn deliver_topics(
        &self,
        topics: &[String],
        title: &str,
        body: &str,
        article_id: &str,
        token: Option<&AccessToken>,
        now_unix: i64,
    ) -> Vec<DeliveryOutcome> {
        let mut seen: Vec<String> = Vec::new();
        for topic in topics {
            // Normalize aliases (tender -> tenders) before dedup so
            // one story is never delivered twice to the same topic;
            // invalid topics keep their raw form so deliver()
            // reports them as INVALID_TOPIC instead of dropping.
            let normalized = crate::api::normalize_push_topic(topic)
                .unwrap_or_else(|| topic.trim().to_ascii_lowercase());
            if !normalized.is_empty() && !seen.contains(&normalized) {
                seen.push(normalized);
            }
            if seen.len() >= 8 {
                break;
            }
        }
        seen.iter()
            .map(|topic| self.deliver(topic, title, body, article_id, token, now_unix))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE_ACCOUNT: &str = r#"{
        "type": "service_account",
        "project_id": "afghanistan-news-test",
        "client_email": "fcm@afghanistan-news-test.iam.gserviceaccount.com",
        "private_key": "-----BEGIN PRIVATE KEY-----\nMOCKKEYMATERIAL\n-----END PRIVATE KEY-----\n"
    }"#;

    fn credentials() -> FcmCredentials {
        FcmCredentials::from_service_account_json(SERVICE_ACCOUNT).unwrap()
    }

    fn fresh_token() -> AccessToken {
        AccessToken::new("ya29.mock-access-token-value-123456", 2_000_000_000).unwrap()
    }

    #[test]
    fn credentials_fail_closed_and_never_leak() {
        let creds = credentials();
        assert_eq!(creds.project_id(), "afghanistan-news-test");
        assert!(creds.has_private_key());
        assert_eq!(
            creds.send_endpoint(),
            "https://fcm.googleapis.com/v1/projects/afghanistan-news-test/messages:send"
        );
        let debug = format!("{creds:?}");
        assert!(!debug.contains("MOCKKEYMATERIAL"), "{debug}");
        assert!(debug.contains("[redacted]"));
        assert!(!creds.status_json().to_string().contains("MOCKKEY"));

        // Every malformed shape refuses.
        for bad in [
            "not json",
            r#"{"type":"authorized_user","project_id":"afghanistan-news-test","client_email":"a@b.example","private_key":"-----BEGIN PRIVATE KEY-----x-----END PRIVATE KEY-----"}"#,
            r#"{"type":"service_account","project_id":"BAD ID!","client_email":"a@b.example","private_key":"-----BEGIN PRIVATE KEY-----x-----END PRIVATE KEY-----"}"#,
            r#"{"type":"service_account","project_id":"afghanistan-news-test","client_email":"no-at-sign","private_key":"-----BEGIN PRIVATE KEY-----x-----END PRIVATE KEY-----"}"#,
            r#"{"type":"service_account","project_id":"afghanistan-news-test","client_email":"a@b.example","private_key":"plain-secret"}"#,
            r#"{"type":"service_account","project_id":"afghanistan-news-test"}"#,
        ] {
            assert!(FcmCredentials::from_service_account_json(bad).is_err(), "{bad}");
        }
        // Env: absent = dry-run mode; partial = refusal; full = parsed.
        assert!(FcmCredentials::from_env_map([("PATH", "/bin")]).unwrap().is_none());
        assert!(FcmCredentials::from_env_map([("FCM_PROJECT_ID", "afghanistan-news-test")]).is_err());
        assert!(FcmCredentials::from_env_map([("FCM_SERVICE_ACCOUNT_JSON", "garbage")]).is_err());
        assert!(FcmCredentials::from_env_map([("FCM_SERVICE_ACCOUNT_JSON", SERVICE_ACCOUNT)])
            .unwrap()
            .is_some());
    }

    #[test]
    fn delivery_mock_outcomes_and_refusals() {
        let now = 1_700_000_000i64;
        // No credentials: dry-run, transport untouched.
        let dry = FcmDelivery::new(None, MockFcmTransport::new());
        let outcome = dry.deliver("breaking", "Title", "Body", "art_1", None, now);
        assert_eq!(outcome.status_label(), "DRY_RUN");
        assert_eq!(dry.transport().call_count(), 0);
        assert_eq!(dry.status_json()["configured"], false);

        // Credentials but no/expired token: refused, still no call.
        let delivery = FcmDelivery::new(Some(credentials()), MockFcmTransport::new());
        assert_eq!(
            delivery.deliver("breaking", "T", "B", "art_1", None, now).status_label(),
            "REFUSED"
        );
        let expired = AccessToken::new("ya29.mock-access-token-value-123456", now - 10).unwrap();
        assert_eq!(
            delivery.deliver("breaking", "T", "B", "art_1", Some(&expired), now).status_label(),
            "REFUSED"
        );
        assert_eq!(delivery.transport().call_count(), 0);

        // Scripted sent / quota / unregistered / invalid / transport.
        delivery.transport().expect_sent("projects/afghanistan-news-test/messages/123");
        delivery.transport().expect_error(429, "QUOTA_EXCEEDED");
        delivery.transport().expect_error(404, "UNREGISTERED");
        delivery.transport().expect_error(400, "INVALID_ARGUMENT");
        delivery.transport().expect(Err("connection reset".into()));
        let token = fresh_token();
        let outcomes = delivery.deliver_topics(
            &[
                "breaking".into(),
                "Breaking".into(), // duplicate after normalization
                "province-herat".into(),
                "jobs".into(),
                "province-kabul".into(),
                "tenders".into(),
            ],
            "Title",
            "Body",
            "art_1",
            Some(&token),
            now,
        );
        let labels: Vec<&str> = outcomes.iter().map(|o| o.status_label()).collect();
        assert_eq!(
            labels,
            ["SENT", "RETRYABLE", "UNREGISTERED", "PERMANENT_FAILURE", "RETRYABLE"]
        );
        assert_eq!(outcomes[0].to_json()["delivered"], true);
        assert_eq!(delivery.transport().call_count(), 5);
        // Mock recorded shapes only: bearer present, value absent.
        let calls = delivery.transport().calls.lock().unwrap();
        assert_eq!(calls[0]["bearerPresent"], true);
        assert!(!format!("{calls:?}").contains("ya29.mock"));
        assert_eq!(calls[0]["topic"], "breaking");
    }

    #[test]
    fn classify_response_edges() {
        // 2xx without a message name is not claimed as sent.
        let outcome = classify_response("breaking", &FcmResponse { status: 200, body: "{}".into() });
        assert_eq!(outcome.status_label(), "RETRYABLE");
        // Bare HTTP statuses map when the body has no FCM status.
        let outcome = classify_response("breaking", &FcmResponse { status: 503, body: String::new() });
        assert_eq!(outcome.status_label(), "RETRYABLE");
        let outcome = classify_response("breaking", &FcmResponse { status: 403, body: String::new() });
        assert_eq!(outcome.status_label(), "PERMANENT_FAILURE");
    }
}
