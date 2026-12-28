//! Wave-20 native Web Push: the FCM-equivalent push channel for the
//! installable PWA reader, with no Firebase project, no Google
//! account and no APK required.
//!
//! Implemented from the RFCs, in this crate, on `ring` (already in
//! the workspace lockfile via rustls):
//!
//! * RFC 8292 VAPID: P-256 keypair, ES256 JWT (`aud` = push-service
//!   origin, `exp` <= 24h, `sub` contact), `Authorization: vapid
//!   t=..., k=...` header. The private key is PKCS#8 supplied by the
//!   operator via env (`NEWS_VAPID_PRIVATE_KEY_PKCS8`, base64url)
//!   plus `NEWS_VAPID_SUBJECT`; absent = honest `DRY_RUN`, present
//!   but invalid = fail closed. It is never serialized into status
//!   JSON and `Debug` is redacted.
//! * RFC 8291 message encryption: ephemeral P-256 ECDH, HKDF-SHA256
//!   key combining with the subscription auth secret, RFC 8188
//!   `aes128gcm` single record (salt || rs || keyid || ciphertext).
//!   Verified byte-for-byte against the RFC 8291 section 5 example.
//! * RFC 8030 delivery semantics over an injectable transport:
//!   TTL / Urgency / Topic headers, 201 = sent, 404/410 = gone
//!   (prune the subscription), 429/5xx = retryable (Retry-After
//!   honoured), other 4xx = permanent. Nothing reports `Sent`
//!   without a transport response saying so.
//! * A subscription registry (endpoint + p256dh/auth keys + topics)
//!   with SSRF-guarded endpoint validation (https, public host —
//!   the same guard as feed fetching), on-curve key validation,
//!   dedup by endpoint hash, caps, and JSON persistence. Endpoints
//!   and keys are delivery secrets at rest: they are stored because
//!   sending needs them, but never logged or put in status JSON
//!   (only a short hash id is exposed).
//!
//! The small P-256 scalar multiplication at the bottom exists for
//! two things ring deliberately does not expose: validating that a
//! subscription point is on the curve, and the receiver-side
//! decrypt helper used to prove our own ciphertexts round-trip
//! (the browser is the real receiver). Production sending uses
//! ring's ephemeral ECDH and ECDSA throughout.

use crate::api::{normalize_push_topic, sanitize_topics, validate_push_topics};
use crate::normalize::{sha256_hex, stable_id};
use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, ECDH_P256};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;

// ---------------------------------------------------------------------------
// base64url (RFC 4648 section 5, no padding on the wire)
// ---------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn b64url_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(B64[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(B64[n as usize & 63] as char);
        }
    }
    out
}

pub fn b64url_decode(text: &str) -> Result<Vec<u8>, String> {
    let text = text.trim().trim_end_matches('=');
    if text.len() % 4 == 1 {
        return Err("invalid base64url length".into());
    }
    let value = |c: u8| -> Result<u32, String> {
        match c {
            b'A'..=b'Z' => Ok((c - b'A') as u32),
            b'a'..=b'z' => Ok((c - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((c - b'0' + 52) as u32),
            b'-' | b'+' => Ok(62),
            b'_' | b'/' => Ok(63),
            _ => Err("invalid base64url character".into()),
        }
    };
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4 + 3);
    for chunk in bytes.chunks(4) {
        let mut n: u32 = 0;
        for (i, c) in chunk.iter().enumerate() {
            n |= value(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// VAPID identity (RFC 8292)
// ---------------------------------------------------------------------------

/// Server VAPID identity. Construct via [`VapidKeys::generate`] (once,
/// then store the PKCS#8 in the operator's secret store / env) or
/// [`VapidKeys::from_env_map`]. The private key never leaves this
/// type except through the explicit operator export below.
pub struct VapidKeys {
    key_pair: EcdsaKeyPair,
    subject: String,
}

impl std::fmt::Debug for VapidKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VapidKeys")
            .field("public_key", &self.public_key_b64url())
            .field("subject", &self.subject)
            .field("private_key", &"[redacted]")
            .finish()
    }
}

fn valid_subject(subject: &str) -> bool {
    // RFC 8292: sub is a contact URI, mailto: or https:.
    let s = subject.trim();
    s.len() <= 254
        && !s.chars().any(|c| c.is_control() || c.is_whitespace())
        && ((s.starts_with("mailto:") && s[7..].contains('@'))
            || (s.starts_with("https://") && s.len() > 8))
}

/// Generate a fresh VAPID keypair for the operator to persist.
/// Returns the keys plus the base64url PKCS#8 private key document
/// to store in `NEWS_VAPID_PRIVATE_KEY_PKCS8` (secret store / env,
/// never in the repo, never in chat).
pub fn generate_vapid_keys(subject: &str) -> Result<(VapidKeys, String), String> {
    if !valid_subject(subject) {
        return Err("VAPID subject must be a mailto: or https: contact URI".into());
    }
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
        .map_err(|_| "VAPID key generation failed")?;
    let exported = b64url_encode(pkcs8.as_ref());
    let keys = VapidKeys::from_pkcs8_b64url(&exported, subject)?;
    Ok((keys, exported))
}

impl VapidKeys {
    pub fn from_pkcs8_b64url(pkcs8_b64url: &str, subject: &str) -> Result<VapidKeys, String> {
        if !valid_subject(subject) {
            return Err("VAPID subject must be a mailto: or https: contact URI".into());
        }
        let der = b64url_decode(pkcs8_b64url)
            .map_err(|_| "VAPID private key is not valid base64url PKCS#8")?;
        if der.len() > 512 {
            return Err("VAPID private key document is too large".into());
        }
        let rng = SystemRandom::new();
        let key_pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng)
            .map_err(|_| "VAPID private key is not a P-256 PKCS#8 key")?;
        Ok(VapidKeys { key_pair, subject: subject.trim().to_string() })
    }

    /// Environment route. Absent private key = `Ok(None)` (honest
    /// dry-run; the PWA can still be read, push simply is not
    /// offered). Present but invalid, or present without a subject,
    /// = `Err` (fail closed rather than silently never delivering).
    pub fn from_env_map<'a, I>(vars: I) -> Result<Option<VapidKeys>, String>
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let (mut key, mut subject) = (None, None);
        for (name, value) in vars {
            match name {
                "NEWS_VAPID_PRIVATE_KEY_PKCS8" if !value.trim().is_empty() => {
                    key = Some(value.trim().to_string())
                }
                "NEWS_VAPID_SUBJECT" if !value.trim().is_empty() => {
                    subject = Some(value.trim().to_string())
                }
                _ => {}
            }
        }
        match (key, subject) {
            (None, _) => Ok(None),
            (Some(_), None) => {
                Err("NEWS_VAPID_SUBJECT is required with NEWS_VAPID_PRIVATE_KEY_PKCS8".into())
            }
            (Some(key), Some(subject)) => Ok(Some(VapidKeys::from_pkcs8_b64url(&key, &subject)?)),
        }
    }

    /// Uncompressed P-256 public point, base64url — the
    /// `applicationServerKey` the PWA subscribes with. Public.
    pub fn public_key_b64url(&self) -> String {
        b64url_encode(self.key_pair.public_key().as_ref())
    }

    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// Redacted status for console/bootstrap data (public key only).
    pub fn status_json(&self) -> Value {
        json!({
            "configured": true,
            "channel": "web-push",
            "vapidPublicKey": self.public_key_b64url(),
            "subject": self.subject,
        })
    }

    /// RFC 8292 Authorization header value for one push endpoint.
    /// `exp` is capped at 12h from `now_unix` (RFC allows 24h).
    pub fn authorization_header(&self, endpoint: &str, now_unix: i64) -> Result<String, String> {
        let origin = endpoint_origin(endpoint)?;
        let header = b64url_encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = json!({
            "aud": origin,
            "exp": now_unix + 12 * 3600,
            "sub": self.subject,
        });
        let signing_input = format!("{header}.{}", b64url_encode(claims.to_string().as_bytes()));
        let rng = SystemRandom::new();
        let signature = self
            .key_pair
            .sign(&rng, signing_input.as_bytes())
            .map_err(|_| "VAPID JWT signing failed")?;
        let jwt = format!("{signing_input}.{}", b64url_encode(signature.as_ref()));
        Ok(format!("vapid t={jwt}, k={}", self.public_key_b64url()))
    }
}

pub fn unconfigured_status_json() -> Value {
    json!({
        "configured": false,
        "channel": "web-push",
        "mode": "DRY_RUN",
        "detail": "No VAPID key configured; web-push sends record DRY_RUN and nothing is delivered. Generate one with generate_vapid_keys and set NEWS_VAPID_PRIVATE_KEY_PKCS8 + NEWS_VAPID_SUBJECT.",
    })
}

/// `https://host[:port]` origin of a push endpoint (JWT `aud`).
pub fn endpoint_origin(endpoint: &str) -> Result<String, String> {
    let parts = crate::fetch::check_url(endpoint, false)?;
    if parts.scheme != "https" {
        return Err("push endpoint must be https".into());
    }
    if parts.explicit_port && parts.port != 443 {
        Ok(format!("https://{}:{}", parts.host, parts.port))
    } else {
        Ok(format!("https://{}", parts.host))
    }
}

// ---------------------------------------------------------------------------
// Subscription (what the browser's PushManager hands us)
// ---------------------------------------------------------------------------

/// One browser push subscription plus the topics it follows.
/// `endpoint`, `p256dh` and `auth` are delivery secrets at rest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebPushSubscription {
    /// Stable id: hash of the endpoint, safe to expose/log.
    pub id: String,
    pub endpoint: String,
    /// Receiver P-256 public point, base64url (65 bytes decoded).
    pub p256dh: String,
    /// Receiver auth secret, base64url (16 bytes decoded).
    pub auth: String,
    pub topics: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub active: bool,
    pub created_ms: u128,
    pub updated_ms: u128,
}

impl WebPushSubscription {
    /// Validate a subscription as received from the PWA
    /// (`PushSubscription.toJSON()` shape: endpoint + keys.p256dh /
    /// keys.auth) or the flat shape. Fails closed on anything
    /// malformed: non-https or SSRF-suspect endpoint, off-curve or
    /// wrong-size keys, wrong-size auth secret.
    pub fn validate(
        endpoint: &str,
        p256dh_b64url: &str,
        auth_b64url: &str,
        topics: &[String],
        language: Option<&str>,
        now_ms: u128,
    ) -> Result<WebPushSubscription, String> {
        let endpoint = endpoint.trim();
        if endpoint.len() > 2048 {
            return Err("push endpoint is too long".into());
        }
        endpoint_origin(endpoint)?;
        let p256dh = b64url_decode(p256dh_b64url)
            .map_err(|_| "subscription p256dh is not base64url")?;
        if p256dh.len() != 65 || p256dh[0] != 0x04 || !p256_point_on_curve(&p256dh) {
            return Err("subscription p256dh is not an on-curve P-256 point".into());
        }
        let auth = b64url_decode(auth_b64url).map_err(|_| "subscription auth is not base64url")?;
        if auth.len() != 16 {
            return Err("subscription auth secret must be 16 bytes".into());
        }
        let language = match language {
            Some(lang) if !lang.trim().is_empty() => Some(
                crate::normalize::normalize_language_tag(lang)
                    .map(str::to_string)
                    .ok_or("unsupported language (fa|ps|en)")?,
            ),
            _ => None,
        };
        // Strict topic validation: a bogus topic is refused here,
        // not stored as a subscription that never matches.
        let topics = validate_push_topics(topics)?;
        Ok(WebPushSubscription {
            id: stable_id("wpush", &sha256_hex(endpoint.as_bytes())),
            endpoint: endpoint.to_string(),
            p256dh: b64url_encode(&p256dh),
            auth: b64url_encode(&auth),
            topics,
            language,
            active: true,
            created_ms: now_ms,
            updated_ms: now_ms,
        })
    }

    /// Public view: id/topics/language only, never endpoint or keys.
    pub fn public_json(&self) -> Value {
        json!({
            "subscriptionId": self.id,
            "topics": self.topics,
            "language": self.language,
            "active": self.active,
        })
    }
}

/// Registry of web-push subscriptions. Idempotent per endpoint;
/// `prune_gone` removes subscriptions the push service reported
/// 404/410 for, so dead endpoints are never retried forever.
#[derive(Debug, Default)]
pub struct WebPushRegistry {
    subscriptions: Vec<WebPushSubscription>,
}

pub const MAX_WEBPUSH_SUBSCRIPTIONS: usize = 100_000;

impl WebPushRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.subscriptions.iter().filter(|s| s.active).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn subscribe(&mut self, mut sub: WebPushSubscription) -> Result<Value, String> {
        if let Some(existing) = self.subscriptions.iter_mut().find(|s| s.id == sub.id) {
            sub.created_ms = existing.created_ms;
            *existing = sub;
            return Ok(existing.public_json());
        }
        if self.subscriptions.len() >= MAX_WEBPUSH_SUBSCRIPTIONS {
            return Err("web-push registry is full".into());
        }
        let view = sub.public_json();
        self.subscriptions.push(sub);
        Ok(view)
    }

    pub fn unsubscribe(&mut self, subscription_id: &str) -> bool {
        match self.subscriptions.iter_mut().find(|s| s.id == subscription_id) {
            Some(s) if s.active => {
                s.active = false;
                true
            }
            _ => false,
        }
    }

    /// Active subscriptions following a topic (delivery audience).
    pub fn audience(&self, topic: &str) -> Vec<&WebPushSubscription> {
        let topic = normalize_push_topic(topic)
            .unwrap_or_else(|| topic.trim().to_ascii_lowercase());
        self.subscriptions
            .iter()
            .filter(|s| s.active && s.topics.iter().any(|t| *t == topic))
            .collect()
    }

    pub fn audience_count(&self, topic: &str) -> usize {
        self.audience(topic).len()
    }

    /// Remove subscriptions reported gone by the push service.
    /// Returns how many were actually pruned.
    pub fn prune_gone(&mut self, subscription_ids: &[String]) -> usize {
        let before = self.subscriptions.len();
        self.subscriptions.retain(|s| !subscription_ids.contains(&s.id));
        before - self.subscriptions.len()
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.subscriptions).map_err(|e| e.to_string())
    }

    /// Load persisted subscriptions. Every row is re-validated
    /// (endpoint guard, on-curve key, auth size, topics) so a
    /// hand-edited/corrupt file fails closed instead of aiming
    /// encrypted payloads at an internal address.
    pub fn from_json(text: &str) -> Result<WebPushRegistry, String> {
        if text.len() > 64 * 1024 * 1024 {
            return Err("web-push registry JSON is too large".into());
        }
        let rows: Vec<WebPushSubscription> =
            serde_json::from_str(text).map_err(|e| e.to_string())?;
        if rows.len() > MAX_WEBPUSH_SUBSCRIPTIONS {
            return Err("web-push registry has too many subscriptions".into());
        }
        let mut seen = HashSet::new();
        let mut subscriptions = Vec::with_capacity(rows.len());
        for row in rows {
            // Rows persisted before topic validation may carry
            // bogus topics: drop those, keep the subscription.
            let legacy_topics = sanitize_topics(&row.topics);
            let mut checked = WebPushSubscription::validate(
                &row.endpoint,
                &row.p256dh,
                &row.auth,
                &legacy_topics,
                row.language.as_deref(),
                row.created_ms,
            )?;
            if checked.id != row.id || !seen.insert(row.id.clone()) {
                return Err("web-push registry has a duplicate or mismatched id".into());
            }
            checked.active = row.active;
            checked.updated_ms = row.updated_ms;
            subscriptions.push(checked);
        }
        Ok(WebPushRegistry { subscriptions })
    }

    /// Load from `path` (missing file = empty registry).
    pub fn load_from_path(path: &std::path::Path) -> Result<WebPushRegistry, String> {
        match crate::persist::read_locked(path)? {
            Some(raw) => WebPushRegistry::from_json(&raw),
            None => Ok(WebPushRegistry::new()),
        }
    }

    /// Persist atomically under the file lock (see
    /// [`crate::persist`]); subscription endpoints/keys are
    /// delivery secrets, so the file should live in a private dir.
    pub fn save_to_path(&self, path: &std::path::Path) -> Result<(), String> {
        crate::persist::atomic_write(path, self.to_json()?.as_bytes())
    }

    /// Subscribe and persist as one locked transaction
    /// (load-modify-save under the inter-process lock), so
    /// concurrent subscribes cannot lose each other.
    pub fn subscribe_persisted(
        &mut self,
        path: &std::path::Path,
        sub: WebPushSubscription,
    ) -> Result<Value, String> {
        let _lock = crate::persist::FileLock::acquire(path)?;
        let mut registry = match crate::persist::read_unlocked(path)? {
            Some(raw) => WebPushRegistry::from_json(&raw)?,
            None => WebPushRegistry::new(),
        };
        let view = registry.subscribe(sub)?;
        crate::persist::atomic_write_locked(path, registry.to_json()?.as_bytes())?;
        *self = registry;
        Ok(view)
    }

    /// Unsubscribe and persist as one locked transaction.
    pub fn unsubscribe_persisted(
        &mut self,
        path: &std::path::Path,
        subscription_id: &str,
    ) -> Result<bool, String> {
        let _lock = crate::persist::FileLock::acquire(path)?;
        let mut registry = match crate::persist::read_unlocked(path)? {
            Some(raw) => WebPushRegistry::from_json(&raw)?,
            None => WebPushRegistry::new(),
        };
        let removed = registry.unsubscribe(subscription_id);
        if removed {
            crate::persist::atomic_write_locked(path, registry.to_json()?.as_bytes())?;
        }
        *self = registry;
        Ok(removed)
    }
}

// ---------------------------------------------------------------------------
// RFC 8291 encryption
// ---------------------------------------------------------------------------

/// Plaintext ceiling: push services cap the body at 4096 bytes;
/// header (86) + delimiter (1) + GCM tag (16) leaves 3993.
pub const MAX_PUSH_PLAINTEXT: usize = 3993;
const RECORD_SIZE: u32 = 4096;

/// ring HKDF output-length marker (expand length != digest length
/// for the 16-byte CEK / 12-byte nonce).
struct OkmLen(usize);
impl ring::hkdf::KeyType for OkmLen {
    fn len(&self) -> usize {
        self.0
    }
}

fn hkdf_expand_ikm(ecdh_secret: &[u8], auth_secret: &[u8], ua_public: &[u8], as_public: &[u8]) -> [u8; 32] {
    let salt = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, auth_secret);
    let prk = salt.extract(ecdh_secret);
    let mut info = Vec::with_capacity(14 + 65 + 65);
    info.extend_from_slice(b"WebPush: info\0");
    info.extend_from_slice(ua_public);
    info.extend_from_slice(as_public);
    let info_refs: [&[u8]; 1] = [&info];
    let okm = prk.expand(&info_refs, OkmLen(32)).expect("32-byte expand");
    let mut ikm = [0u8; 32];
    okm.fill(&mut ikm).expect("32-byte fill");
    ikm
}

fn content_keys(ikm: &[u8; 32], salt: &[u8; 16]) -> ([u8; 16], [u8; 12]) {
    let prk = ring::hkdf::Salt::new(ring::hkdf::HKDF_SHA256, salt).extract(ikm);
    let mut cek = [0u8; 16];
    prk.expand(&[b"Content-Encoding: aes128gcm\0"], OkmLen(16))
        .expect("16-byte expand")
        .fill(&mut cek)
        .expect("16-byte fill");
    let mut nonce = [0u8; 12];
    prk.expand(&[b"Content-Encoding: nonce\0"], OkmLen(12))
        .expect("12-byte expand")
        .fill(&mut nonce)
        .expect("12-byte fill");
    (cek, nonce)
}

/// Assemble the aes128gcm body from an already-computed ECDH secret.
/// Split out so the RFC 8291 section 5 vector (which publishes the
/// intermediate secret) verifies this exact code path.
fn seal_with_secret(
    plaintext: &[u8],
    ecdh_secret: &[u8],
    auth_secret: &[u8],
    ua_public: &[u8],
    as_public: &[u8],
    salt: &[u8; 16],
) -> Result<Vec<u8>, String> {
    if plaintext.len() > MAX_PUSH_PLAINTEXT {
        return Err(format!("push plaintext exceeds {MAX_PUSH_PLAINTEXT} bytes"));
    }
    let ikm = hkdf_expand_ikm(ecdh_secret, auth_secret, ua_public, as_public);
    let (cek, nonce) = content_keys(&ikm, salt);
    let key = ring::aead::LessSafeKey::new(
        ring::aead::UnboundKey::new(&ring::aead::AES_128_GCM, &cek)
            .map_err(|_| "content key rejected")?,
    );
    let mut record = plaintext.to_vec();
    record.push(0x02); // RFC 8188 last-record padding delimiter
    key.seal_in_place_append_tag(
        ring::aead::Nonce::assume_unique_for_key(nonce),
        ring::aead::Aad::empty(),
        &mut record,
    )
    .map_err(|_| "push encryption failed")?;
    let mut body = Vec::with_capacity(86 + record.len());
    body.extend_from_slice(salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(as_public.len() as u8);
    body.extend_from_slice(as_public);
    body.extend_from_slice(&record);
    Ok(body)
}

/// Encrypt one payload for one subscription (fresh ephemeral key
/// and salt per message, via ring).
pub fn encrypt_payload(sub: &WebPushSubscription, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let ua_public = b64url_decode(&sub.p256dh)?;
    let auth_secret = b64url_decode(&sub.auth)?;
    let rng = SystemRandom::new();
    let ephemeral = EphemeralPrivateKey::generate(&ECDH_P256, &rng)
        .map_err(|_| "ephemeral key generation failed")?;
    let as_public = ephemeral
        .compute_public_key()
        .map_err(|_| "ephemeral public key failed")?
        .as_ref()
        .to_vec();
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| "salt generation failed")?;
    let peer = UnparsedPublicKey::new(&ECDH_P256, &ua_public);
    agree_ephemeral(ephemeral, &peer, |secret| {
        seal_with_secret(plaintext, secret, &auth_secret, &ua_public, &as_public, &salt)
    })
    .map_err(|_| "ECDH with subscription key failed")?
}

/// Receiver-side decrypt, for proving our own ciphertexts (the
/// browser is the production receiver). `ua_private_scalar` is the
/// receiver's 32-byte P-256 scalar; `auth_secret` its 16-byte
/// secret. Rejects a missing/wrong padding delimiter per RFC 8188.
pub fn decrypt_payload(
    body: &[u8],
    ua_private_scalar: &[u8],
    ua_public: &[u8],
    auth_secret: &[u8],
) -> Result<Vec<u8>, String> {
    if body.len() < 86 + 17 {
        return Err("push body too short".into());
    }
    let salt: [u8; 16] = body[..16].try_into().unwrap();
    let record_size = u32::from_be_bytes(body[16..20].try_into().unwrap());
    if record_size < 18 {
        return Err("push record size invalid".into());
    }
    let key_len = body[20] as usize;
    if key_len != 65 || body.len() < 21 + key_len + 17 {
        return Err("push key id invalid".into());
    }
    let as_public = &body[21..21 + key_len];
    if !p256_point_on_curve(as_public) {
        return Err("push sender key is not on curve".into());
    }
    let ecdh_secret = p256_ecdh(ua_private_scalar, as_public)
        .ok_or("ECDH with sender key failed")?;
    let ikm = hkdf_expand_ikm(&ecdh_secret, auth_secret, ua_public, as_public);
    let (cek, nonce) = content_keys(&ikm, &salt);
    let key = ring::aead::LessSafeKey::new(
        ring::aead::UnboundKey::new(&ring::aead::AES_128_GCM, &cek)
            .map_err(|_| "content key rejected")?,
    );
    let mut record = body[21 + key_len..].to_vec();
    let opened = key
        .open_in_place(
            ring::aead::Nonce::assume_unique_for_key(nonce),
            ring::aead::Aad::empty(),
            &mut record,
        )
        .map_err(|_| "push decryption failed")?
        .to_vec();
    // Strip zero padding; the last non-zero octet must be 0x02.
    let mut end = opened.len();
    while end > 0 && opened[end - 1] == 0 {
        end -= 1;
    }
    if end == 0 || opened[end - 1] != 0x02 {
        return Err("push padding delimiter invalid".into());
    }
    Ok(opened[..end - 1].to_vec())
}

/// Notification payload the service worker renders. Capped well
/// under the plaintext ceiling; deep link is same-origin reader.
pub fn notification_payload(title: &str, body: &str, article_id: &str, topic: &str) -> Value {
    let title: String = title.chars().take(120).collect();
    let body: String = body.chars().take(400).collect();
    let article_id: String = article_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(128)
        .collect();
    json!({
        "title": title,
        "body": body,
        "articleId": article_id,
        "topic": sanitize_topics(&[topic.to_string()]).into_iter().next().unwrap_or_else(|| "breaking".into()),
        "url": format!("/reader/article/{article_id}"),
        "tag": format!("news-{article_id}"),
    })
}

// ---------------------------------------------------------------------------
// Delivery (RFC 8030) over an injectable transport
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebPushRequest {
    pub endpoint: String,
    /// Header pairs; Authorization carries the VAPID JWT (public
    /// claims + signature, no private material).
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebPushResponse {
    pub status: u16,
    pub retry_after_secs: Option<u64>,
}

pub trait WebPushTransport {
    fn send(&self, request: &WebPushRequest) -> Result<WebPushResponse, String>;
}

/// Scripted mock: records request shapes (endpoint host, header
/// names, body length — never the endpoint path, which is a
/// capability URL) and replays queued responses.
#[derive(Default)]
pub struct MockWebPushTransport {
    queue: Mutex<VecDeque<Result<WebPushResponse, String>>>,
    calls: Mutex<Vec<Value>>,
}

impl MockWebPushTransport {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn expect_status(&self, status: u16) {
        self.queue.lock().unwrap().push_back(Ok(WebPushResponse {
            status,
            retry_after_secs: None,
        }));
    }
    pub fn expect_retry_after(&self, status: u16, secs: u64) {
        self.queue.lock().unwrap().push_back(Ok(WebPushResponse {
            status,
            retry_after_secs: Some(secs),
        }));
    }
    pub fn expect_error(&self, message: &str) {
        self.queue.lock().unwrap().push_back(Err(message.to_string()));
    }
    pub fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
    pub fn calls(&self) -> Vec<Value> {
        self.calls.lock().unwrap().clone()
    }
}

impl WebPushTransport for MockWebPushTransport {
    fn send(&self, request: &WebPushRequest) -> Result<WebPushResponse, String> {
        let host = endpoint_origin(&request.endpoint).unwrap_or_default();
        self.calls.lock().unwrap().push(json!({
            "origin": host,
            "headers": request.headers.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
            "bodyBytes": request.body.len(),
            "contentEncoding": request.headers.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-encoding"))
                .map(|(_, v)| v.clone()),
        }));
        self.queue
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err("mock transport: no scripted response".into()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebPushOutcome {
    Sent { subscription_id: String },
    /// Push service says the subscription is dead (404/410): prune.
    Gone { subscription_id: String },
    Retryable { subscription_id: String, retry_after_secs: Option<u64>, detail: String },
    PermanentFailure { subscription_id: String, detail: String },
    /// No VAPID key configured: nothing was sent, honestly.
    DryRun { subscription_id: String },
}

impl WebPushOutcome {
    pub fn status_label(&self) -> &'static str {
        match self {
            WebPushOutcome::Sent { .. } => "SENT",
            WebPushOutcome::Gone { .. } => "GONE",
            WebPushOutcome::Retryable { .. } => "RETRYABLE",
            WebPushOutcome::PermanentFailure { .. } => "PERMANENT_FAILURE",
            WebPushOutcome::DryRun { .. } => "DRY_RUN",
        }
    }
    pub fn subscription_id(&self) -> &str {
        match self {
            WebPushOutcome::Sent { subscription_id }
            | WebPushOutcome::Gone { subscription_id }
            | WebPushOutcome::Retryable { subscription_id, .. }
            | WebPushOutcome::PermanentFailure { subscription_id, .. }
            | WebPushOutcome::DryRun { subscription_id } => subscription_id,
        }
    }
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "subscriptionId": self.subscription_id(),
            "status": self.status_label(),
            "delivered": matches!(self, WebPushOutcome::Sent { .. }),
        });
        match self {
            WebPushOutcome::Retryable { retry_after_secs, detail, .. } => {
                value["retryAfterSecs"] = json!(retry_after_secs);
                value["detail"] = json!(detail);
            }
            WebPushOutcome::PermanentFailure { detail, .. } => {
                value["detail"] = json!(detail);
            }
            _ => {}
        }
        value
    }
}

pub fn classify_response(subscription_id: &str, response: &WebPushResponse) -> WebPushOutcome {
    let id = subscription_id.to_string();
    match response.status {
        200..=299 => WebPushOutcome::Sent { subscription_id: id },
        404 | 410 => WebPushOutcome::Gone { subscription_id: id },
        429 | 500..=599 => WebPushOutcome::Retryable {
            subscription_id: id,
            retry_after_secs: response.retry_after_secs,
            detail: format!("push service HTTP {}", response.status),
        },
        status => WebPushOutcome::PermanentFailure {
            subscription_id: id,
            detail: format!("push service HTTP {status}"),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    VeryLow,
    Low,
    Normal,
    High,
}

impl Urgency {
    pub fn as_str(&self) -> &'static str {
        match self {
            Urgency::VeryLow => "very-low",
            Urgency::Low => "low",
            Urgency::Normal => "normal",
            Urgency::High => "high",
        }
    }
}

/// Delivery engine: encrypts per subscription, signs VAPID per
/// endpoint origin, sends via the transport, classifies honestly.
/// Without VAPID keys every send is `DryRun` and the transport is
/// never called.
pub struct WebPushDelivery<T: WebPushTransport> {
    keys: Option<VapidKeys>,
    transport: T,
}

impl<T: WebPushTransport> WebPushDelivery<T> {
    pub fn new(keys: Option<VapidKeys>, transport: T) -> Self {
        WebPushDelivery { keys, transport }
    }
    pub fn transport(&self) -> &T {
        &self.transport
    }
    pub fn configured(&self) -> bool {
        self.keys.is_some()
    }
    pub fn status_json(&self) -> Value {
        match &self.keys {
            Some(keys) => keys.status_json(),
            None => unconfigured_status_json(),
        }
    }

    pub fn deliver(
        &self,
        sub: &WebPushSubscription,
        payload: &Value,
        ttl_secs: u64,
        urgency: Urgency,
        topic: Option<&str>,
        now_unix: i64,
    ) -> WebPushOutcome {
        let id = sub.id.clone();
        let Some(keys) = &self.keys else {
            return WebPushOutcome::DryRun { subscription_id: id };
        };
        let plaintext = payload.to_string();
        let body = match encrypt_payload(sub, plaintext.as_bytes()) {
            Ok(body) => body,
            Err(detail) => return WebPushOutcome::PermanentFailure { subscription_id: id, detail },
        };
        let authorization = match keys.authorization_header(&sub.endpoint, now_unix) {
            Ok(header) => header,
            Err(detail) => return WebPushOutcome::PermanentFailure { subscription_id: id, detail },
        };
        let mut headers = vec![
            ("Authorization".to_string(), authorization),
            ("Content-Encoding".to_string(), "aes128gcm".to_string()),
            ("Content-Type".to_string(), "application/octet-stream".to_string()),
            // TTL is required by RFC 8030; cap at 28 days.
            ("TTL".to_string(), ttl_secs.min(28 * 24 * 3600).to_string()),
            ("Urgency".to_string(), urgency.as_str().to_string()),
        ];
        if let Some(topic) = topic {
            // Topic replaces an undelivered message with the same
            // topic; RFC 8030 caps it at 32 url-safe characters.
            let topic: String = topic
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .take(32)
                .collect();
            if !topic.is_empty() {
                headers.push(("Topic".to_string(), topic));
            }
        }
        let request = WebPushRequest { endpoint: sub.endpoint.clone(), headers, body };
        match self.transport.send(&request) {
            Ok(response) => classify_response(&id, &response),
            Err(detail) => WebPushOutcome::Retryable {
                subscription_id: id,
                retry_after_secs: None,
                detail,
            },
        }
    }

    /// Deliver one notification to every active subscription on a
    /// topic; returns outcomes plus the ids to prune (gone).
    pub fn deliver_topic(
        &self,
        registry: &WebPushRegistry,
        topic: &str,
        title: &str,
        body: &str,
        article_id: &str,
        now_unix: i64,
    ) -> (Vec<WebPushOutcome>, Vec<String>) {
        // Unknown topic: no audience can exist for it; deliver to
        // nobody rather than relabelling it `breaking`.
        let Some(topic) = normalize_push_topic(topic) else {
            return (Vec::new(), Vec::new());
        };
        let payload = notification_payload(title, body, article_id, &topic);
        let mut outcomes = Vec::new();
        let mut prune = Vec::new();
        for sub in registry.audience(&topic) {
            let outcome = self.deliver(sub, &payload, 24 * 3600, Urgency::High, Some(&topic), now_unix);
            if matches!(outcome, WebPushOutcome::Gone { .. }) {
                prune.push(outcome.subscription_id().to_string());
            }
            outcomes.push(outcome);
        }
        (outcomes, prune)
    }
}

// ---------------------------------------------------------------------------
// Minimal P-256 arithmetic (point validation + receiver decrypt proof)
// ---------------------------------------------------------------------------
//
// Jacobian coordinates over GF(p), a = -3. Correctness is pinned by
// the RFC 8291 vectors in the tests (scalar * G must reproduce the
// published public keys). This is not constant-time and is never
// used with the server's VAPID key or for production sending —
// ring does that. Its only secret input is a receiver scalar in
// the local decrypt-proof helper.

type Fe = [u64; 4]; // little-endian limbs, always reduced mod p

const P: Fe = [
    0xFFFF_FFFF_FFFF_FFFF,
    0x0000_0000_FFFF_FFFF,
    0x0000_0000_0000_0000,
    0xFFFF_FFFF_0000_0001,
];
const B: Fe = [
    0x3BCE_3C3E_27D2_604B,
    0x651D_06B0_CC53_B0F6,
    0xB3EB_BD55_7698_86BC,
    0x5AC6_35D8_AA3A_93E7,
];
const GX: Fe = [
    0xF4A1_3945_D898_C296,
    0x7703_7D81_2DEB_33A0,
    0xF8BC_E6E5_63A4_40F2,
    0x6B17_D1F2_E12C_4247,
];
const GY: Fe = [
    0xCBB6_4068_37BF_51F5,
    0x2BCE_3357_6B31_5ECE,
    0x8EE7_EB4A_7C0F_9E16,
    0x4FE3_42E2_FE1A_7F9B,
];
const ORDER_N: Fe = [
    0xF3B9_CAC2_FC63_2551,
    0xBCE6_FAAD_A717_9E84,
    0xFFFF_FFFF_FFFF_FFFF,
    0xFFFF_FFFF_0000_0000,
];

fn fe_from_bytes(bytes: &[u8]) -> Fe {
    let mut out = [0u64; 4];
    for (i, byte) in bytes.iter().rev().enumerate() {
        out[i / 8] |= (*byte as u64) << (8 * (i % 8));
    }
    out
}

fn fe_to_bytes(fe: &Fe) -> [u8; 32] {
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[31 - i] = (fe[i / 8] >> (8 * (i % 8))) as u8;
    }
    out
}

fn fe_cmp(a: &Fe, b: &Fe) -> std::cmp::Ordering {
    for i in (0..4).rev() {
        match a[i].cmp(&b[i]) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

/// a - b assuming a >= b (raw, no modular reduction).
fn fe_sub_raw(a: &Fe, b: &Fe) -> Fe {
    let mut out = [0u64; 4];
    let mut borrow = 0u64;
    for i in 0..4 {
        let (v, b1) = a[i].overflowing_sub(b[i]);
        let (v, b2) = v.overflowing_sub(borrow);
        out[i] = v;
        borrow = (b1 || b2) as u64;
    }
    out
}

fn fe_add(a: &Fe, b: &Fe) -> Fe {
    let mut out = [0u64; 4];
    let mut carry = 0u128;
    for i in 0..4 {
        let v = a[i] as u128 + b[i] as u128 + carry;
        out[i] = v as u64;
        carry = v >> 64;
    }
    if carry > 0 || fe_cmp(&out, &P) != std::cmp::Ordering::Less {
        out = fe_sub_raw(&out, &P);
    }
    out
}

fn fe_sub(a: &Fe, b: &Fe) -> Fe {
    if fe_cmp(a, b) == std::cmp::Ordering::Less {
        let sum = {
            let mut out = [0u64; 4];
            let mut carry = 0u128;
            for i in 0..4 {
                let v = a[i] as u128 + P[i] as u128 + carry;
                out[i] = v as u64;
                carry = v >> 64;
            }
            out
        };
        fe_sub_raw(&sum, b)
    } else {
        fe_sub_raw(a, b)
    }
}

fn fe_mul(a: &Fe, b: &Fe) -> Fe {
    let mut wide = [0u64; 8];
    for i in 0..4 {
        let mut carry = 0u128;
        for j in 0..4 {
            let v = a[i] as u128 * b[j] as u128 + wide[i + j] as u128 + carry;
            wide[i + j] = v as u64;
            carry = v >> 64;
        }
        wide[i + 4] = carry as u64;
    }
    // Reduce mod p by binary long division (simple, auditable;
    // speed is irrelevant at push-notification rates).
    let mut rem: Fe = [0; 4];
    for bit in (0..512).rev() {
        // rem <<= 1; rem |= next bit
        let mut carry = (wide[bit / 64] >> (bit % 64)) & 1;
        for limb in rem.iter_mut() {
            let next = *limb >> 63;
            *limb = (*limb << 1) | carry;
            carry = next;
        }
        // rem < p before the shift, so after it rem < 2p+1; the
        // shift can carry out of bit 255 (p is close to 2^256), in
        // which case the wrapping subtraction still yields the
        // correct reduced value.
        if carry > 0 || fe_cmp(&rem, &P) != std::cmp::Ordering::Less {
            rem = fe_sub_raw(&rem, &P);
        }
    }
    rem
}

fn fe_inv(a: &Fe) -> Fe {
    // Fermat: a^(p-2) mod p.
    let mut exp = fe_sub_raw(&P, &[2, 0, 0, 0]);
    let mut result: Fe = [1, 0, 0, 0];
    let mut base = *a;
    while exp != [0; 4] {
        if exp[0] & 1 == 1 {
            result = fe_mul(&result, &base);
        }
        base = fe_mul(&base, &base);
        // exp >>= 1
        for i in 0..4 {
            exp[i] >>= 1;
            if i < 3 {
                exp[i] |= exp[i + 1] << 63;
            }
        }
    }
    result
}

#[derive(Clone, Copy)]
struct Jac {
    x: Fe,
    y: Fe,
    z: Fe, // z == 0 => point at infinity
}

fn jac_double(p: &Jac) -> Jac {
    if p.z == [0; 4] || p.y == [0; 4] {
        return Jac { x: [0; 4], y: [1, 0, 0, 0], z: [0; 4] };
    }
    let yy = fe_mul(&p.y, &p.y);
    let s = fe_mul(&[4, 0, 0, 0], &fe_mul(&p.x, &yy));
    let zz = fe_mul(&p.z, &p.z);
    let m = fe_mul(
        &[3, 0, 0, 0],
        &fe_mul(&fe_sub(&p.x, &zz), &fe_add(&p.x, &zz)),
    );
    let x = fe_sub(&fe_mul(&m, &m), &fe_add(&s, &s));
    let y = fe_sub(
        &fe_mul(&m, &fe_sub(&s, &x)),
        &fe_mul(&[8, 0, 0, 0], &fe_mul(&yy, &yy)),
    );
    let z = fe_mul(&[2, 0, 0, 0], &fe_mul(&p.y, &p.z));
    Jac { x, y, z }
}

/// Jacobian + affine (mixed addition).
fn jac_add_affine(p: &Jac, qx: &Fe, qy: &Fe) -> Jac {
    if p.z == [0; 4] {
        return Jac { x: *qx, y: *qy, z: [1, 0, 0, 0] };
    }
    let z1z1 = fe_mul(&p.z, &p.z);
    let u2 = fe_mul(qx, &z1z1);
    let s2 = fe_mul(qy, &fe_mul(&p.z, &z1z1));
    let h = fe_sub(&u2, &p.x);
    let r = fe_mul(&[2, 0, 0, 0], &fe_sub(&s2, &p.y));
    if h == [0; 4] {
        if r == [0; 4] {
            return jac_double(p);
        }
        return Jac { x: [0; 4], y: [1, 0, 0, 0], z: [0; 4] };
    }
    let hh = fe_mul(&h, &h);
    let i = fe_mul(&[4, 0, 0, 0], &hh);
    let j = fe_mul(&h, &i);
    let v = fe_mul(&p.x, &i);
    let x = fe_sub(&fe_sub(&fe_mul(&r, &r), &j), &fe_add(&v, &v));
    let y = fe_sub(
        &fe_mul(&r, &fe_sub(&v, &x)),
        &fe_mul(&[2, 0, 0, 0], &fe_mul(&p.y, &j)),
    );
    let z = fe_mul(&[2, 0, 0, 0], &fe_mul(&p.z, &h));
    Jac { x, y, z }
}

fn scalar_mul(scalar: &[u8], qx: &Fe, qy: &Fe) -> Option<(Fe, Fe)> {
    let k = fe_from_bytes(scalar);
    if k == [0; 4] || fe_cmp(&k, &ORDER_N) != std::cmp::Ordering::Less {
        return None;
    }
    let mut acc = Jac { x: [0; 4], y: [1, 0, 0, 0], z: [0; 4] };
    for bit in (0..256).rev() {
        acc = jac_double(&acc);
        if (k[bit / 64] >> (bit % 64)) & 1 == 1 {
            acc = jac_add_affine(&acc, qx, qy);
        }
    }
    if acc.z == [0; 4] {
        return None;
    }
    let z_inv = fe_inv(&acc.z);
    let z_inv2 = fe_mul(&z_inv, &z_inv);
    let x = fe_mul(&acc.x, &z_inv2);
    let y = fe_mul(&acc.y, &fe_mul(&z_inv2, &z_inv));
    Some((x, y))
}

/// True when the 65-byte uncompressed point lies on P-256.
pub fn p256_point_on_curve(point: &[u8]) -> bool {
    if point.len() != 65 || point[0] != 0x04 {
        return false;
    }
    let x = fe_from_bytes(&point[1..33]);
    let y = fe_from_bytes(&point[33..65]);
    if fe_cmp(&x, &P) != std::cmp::Ordering::Less || fe_cmp(&y, &P) != std::cmp::Ordering::Less {
        return false;
    }
    // y^2 = x^3 - 3x + b (mod p)
    let lhs = fe_mul(&y, &y);
    let rhs = fe_add(
        &fe_sub(&fe_mul(&fe_mul(&x, &x), &x), &fe_mul(&[3, 0, 0, 0], &x)),
        &B,
    );
    lhs == rhs
}

/// Public point (65 bytes) for a 32-byte scalar. Used by tests and
/// the wave-20 example to mint a receiver keypair for the decrypt
/// proof; production receivers are browsers.
pub fn p256_public_from_scalar(scalar: &[u8]) -> Option<Vec<u8>> {
    let (x, y) = scalar_mul(scalar, &GX, &GY)?;
    let mut out = vec![0x04u8];
    out.extend_from_slice(&fe_to_bytes(&x));
    out.extend_from_slice(&fe_to_bytes(&y));
    Some(out)
}

fn p256_ecdh(scalar: &[u8], peer_point: &[u8]) -> Option<Vec<u8>> {
    if !p256_point_on_curve(peer_point) {
        return None;
    }
    let qx = fe_from_bytes(&peer_point[1..33]);
    let qy = fe_from_bytes(&peer_point[33..65]);
    let (x, _) = scalar_mul(scalar, &qx, &qy)?;
    Some(fe_to_bytes(&x).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 8291 section 5 / appendix A published values.
    const UA_PUBLIC: &str =
        "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    const UA_PRIVATE: &str = "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94";
    const AS_PUBLIC: &str =
        "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8";
    const AS_PRIVATE: &str = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw";
    const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";
    const SALT: &str = "DGv6ra1nlYgDCS1FRnbzlw";
    const ECDH_SECRET: &str = "kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs";
    const EXPECTED_BODY: &str = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";

    fn rfc_subscription() -> WebPushSubscription {
        WebPushSubscription::validate(
            "https://push.example.net/push/JzLQ3raZJfFBR0aqvOMsLrt54w4rJUsV",
            UA_PUBLIC,
            AUTH,
            &["breaking".into()],
            Some("en"),
            1_700_000_000_000,
        )
        .unwrap()
    }

    #[test]
    fn p256_scalar_mul_reproduces_rfc_public_keys() {
        for (private, public) in [(UA_PRIVATE, UA_PUBLIC), (AS_PRIVATE, AS_PUBLIC)] {
            let scalar = b64url_decode(private).unwrap();
            let derived = p256_public_from_scalar(&scalar).unwrap();
            assert_eq!(b64url_encode(&derived), public);
            assert!(p256_point_on_curve(&derived));
        }
        // ECDH both directions gives the published shared secret.
        let ua_private = b64url_decode(UA_PRIVATE).unwrap();
        let as_public = b64url_decode(AS_PUBLIC).unwrap();
        assert_eq!(b64url_encode(&p256_ecdh(&ua_private, &as_public).unwrap()), ECDH_SECRET);
        // Off-curve / malformed points are refused.
        let mut bad = as_public.clone();
        bad[64] ^= 1;
        assert!(!p256_point_on_curve(&bad));
        assert!(p256_ecdh(&ua_private, &bad).is_none());
        assert!(p256_public_from_scalar(&[0u8; 32]).is_none());
    }

    #[test]
    fn rfc8291_section5_body_matches_byte_for_byte() {
        let plaintext = b"When I grow up, I want to be a watermelon";
        let salt: [u8; 16] = b64url_decode(SALT).unwrap().try_into().unwrap();
        let body = seal_with_secret(
            plaintext,
            &b64url_decode(ECDH_SECRET).unwrap(),
            &b64url_decode(AUTH).unwrap(),
            &b64url_decode(UA_PUBLIC).unwrap(),
            &b64url_decode(AS_PUBLIC).unwrap(),
            &salt,
        )
        .unwrap();
        assert_eq!(body.len(), 144);
        assert_eq!(b64url_encode(&body), EXPECTED_BODY);
        // And the receiver helper opens the published body.
        let opened = decrypt_payload(
            &b64url_decode(EXPECTED_BODY).unwrap(),
            &b64url_decode(UA_PRIVATE).unwrap(),
            &b64url_decode(UA_PUBLIC).unwrap(),
            &b64url_decode(AUTH).unwrap(),
        )
        .unwrap();
        assert_eq!(opened, plaintext);
    }

    #[test]
    fn encrypt_roundtrip_and_tamper_refusal() {
        let sub = rfc_subscription();
        let payload = notification_payload("Kabul road reopened", "Summary", "art_1", "breaking");
        let body = encrypt_payload(&sub, payload.to_string().as_bytes()).unwrap();
        let opened = decrypt_payload(
            &body,
            &b64url_decode(UA_PRIVATE).unwrap(),
            &b64url_decode(UA_PUBLIC).unwrap(),
            &b64url_decode(AUTH).unwrap(),
        )
        .unwrap();
        assert_eq!(opened, payload.to_string().as_bytes());
        let mut tampered = body.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(decrypt_payload(
            &tampered,
            &b64url_decode(UA_PRIVATE).unwrap(),
            &b64url_decode(UA_PUBLIC).unwrap(),
            &b64url_decode(AUTH).unwrap(),
        )
        .is_err());
        assert!(encrypt_payload(&sub, &vec![b'x'; MAX_PUSH_PLAINTEXT + 1]).is_err());
    }

    #[test]
    fn subscription_validation_fails_closed() {
        let ok = rfc_subscription();
        assert_eq!(ok.topics, ["breaking"]);
        assert!(!ok.public_json().to_string().contains("push.example.net"));
        for (endpoint, p256dh, auth) in [
            ("http://push.example.net/x", UA_PUBLIC, AUTH), // not https
            ("https://127.0.0.1/x", UA_PUBLIC, AUTH),       // SSRF literal
            ("https://localhost/x", UA_PUBLIC, AUTH),
            ("https://push.example.net/x", "AAAA", AUTH),   // short key
            ("https://push.example.net/x", UA_PUBLIC, "AAAA"), // short auth
        ] {
            assert!(
                WebPushSubscription::validate(endpoint, p256dh, auth, &[], None, 0).is_err(),
                "{endpoint}"
            );
        }
        // Registry: idempotent subscribe, audience, prune, persistence.
        let mut registry = WebPushRegistry::new();
        registry.subscribe(ok.clone()).unwrap();
        registry.subscribe(ok.clone()).unwrap();
        assert_eq!(registry.len(), 1);
        assert_eq!(registry.audience_count("Breaking"), 1);
        let restored = WebPushRegistry::from_json(&registry.to_json().unwrap()).unwrap();
        assert_eq!(restored.len(), 1);
        let mut registry = restored;
        assert_eq!(registry.prune_gone(&[ok.id.clone()]), 1);
        assert!(registry.is_empty());
        // Corrupt persisted row (internal endpoint) fails closed.
        let evil = registry.to_json().unwrap();
        let mut reg2 = WebPushRegistry::new();
        reg2.subscribe(ok).unwrap();
        let text = reg2.to_json().unwrap().replace("push.example.net", "127.0.0.1");
        assert!(WebPushRegistry::from_json(&text).is_err());
        assert_eq!(evil, "[]");
    }

    #[test]
    fn vapid_jwt_shape_and_env_fail_closed() {
        let (keys, exported) = generate_vapid_keys("mailto:news@example.org").unwrap();
        assert_eq!(b64url_decode(&keys.public_key_b64url()).unwrap().len(), 65);
        let header = keys
            .authorization_header("https://fcm.googleapis.com/wpush/v2/abc", 1_700_000_000)
            .unwrap();
        assert!(header.starts_with("vapid t="));
        assert!(header.contains(&format!(", k={}", keys.public_key_b64url())));
        let jwt = header.trim_start_matches("vapid t=").split(',').next().unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let claims: Value = serde_json::from_slice(&b64url_decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
        assert_eq!(claims["sub"], "mailto:news@example.org");
        assert_eq!(claims["exp"], 1_700_000_000 + 12 * 3600);
        assert_eq!(b64url_decode(parts[2]).unwrap().len(), 64, "ES256 raw r||s");
        // Reload from the exported document gives the same identity.
        let reloaded = VapidKeys::from_env_map([
            ("NEWS_VAPID_PRIVATE_KEY_PKCS8", exported.as_str()),
            ("NEWS_VAPID_SUBJECT", "mailto:news@example.org"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(reloaded.public_key_b64url(), keys.public_key_b64url());
        // Absent = dry-run None; present-but-broken = error.
        assert!(VapidKeys::from_env_map([]).unwrap().is_none());
        assert!(VapidKeys::from_env_map([("NEWS_VAPID_PRIVATE_KEY_PKCS8", "AAAA")]).is_err());
        assert!(generate_vapid_keys("not-a-uri").is_err());
        assert!(!format!("{keys:?}").contains(&exported));
        assert!(!keys.status_json().to_string().contains(&exported));
    }

    #[test]
    fn delivery_classification_and_dry_run() {
        let sub = rfc_subscription();
        let payload = notification_payload("Title", "Body", "art_1", "breaking");
        // Dry run: transport never called.
        let dry = WebPushDelivery::new(None, MockWebPushTransport::new());
        let outcome = dry.deliver(&sub, &payload, 3600, Urgency::High, Some("breaking"), 1_700_000_000);
        assert_eq!(outcome.status_label(), "DRY_RUN");
        assert_eq!(dry.transport().call_count(), 0);

        let (keys, _) = generate_vapid_keys("https://news.example.org/contact").unwrap();
        let delivery = WebPushDelivery::new(Some(keys), MockWebPushTransport::new());
        delivery.transport().expect_status(201);
        delivery.transport().expect_status(410);
        delivery.transport().expect_retry_after(429, 120);
        delivery.transport().expect_status(403);
        delivery.transport().expect_error("connection reset");
        let labels: Vec<&str> = (0..5)
            .map(|_| {
                delivery
                    .deliver(&sub, &payload, 3600, Urgency::High, Some("breaking"), 1_700_000_000)
                    .status_label()
            })
            .collect();
        assert_eq!(labels, ["SENT", "GONE", "RETRYABLE", "PERMANENT_FAILURE", "RETRYABLE"]);
        let calls = delivery.transport().calls();
        assert_eq!(calls[0]["origin"], "https://push.example.net");
        assert_eq!(calls[0]["contentEncoding"], "aes128gcm");
        assert!(!format!("{calls:?}").contains("JzLQ3raZ"), "endpoint capability path never recorded");

        // Topic delivery prunes gone subscriptions.
        let mut registry = WebPushRegistry::new();
        registry.subscribe(sub.clone()).unwrap();
        delivery.transport().expect_status(404);
        let (outcomes, prune) =
            delivery.deliver_topic(&registry, "breaking", "T", "B", "art_1", 1_700_000_000);
        assert_eq!(outcomes[0].status_label(), "GONE");
        assert_eq!(registry.prune_gone(&prune), 1);
    }

    #[test]
    fn b64url_roundtrip() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
            assert_eq!(b64url_decode(&b64url_encode(data)).unwrap(), data);
        }
        assert!(b64url_decode("a").is_err());
        assert!(b64url_decode("a*b").is_err());
    }
}
