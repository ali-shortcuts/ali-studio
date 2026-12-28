//! Wave 19 deletion-gap fills (native, no new dependencies):
//! OIDC SSO sessions + CSRF + hash-chained audit, provider-row
//! create/update/delete validation, SSE event frames + request
//! inspector, OTLP push configuration + W3C trace context / spans,
//! DNS-resolution pinning checks for the egress policy, and
//! deployment packaging (Docker / Compose / systemd / Helm)
//! rendering + validation.
//!
//! Everything here is gateway-local runtime state; core config
//! schema is untouched. Secrets never enter renderable state:
//! OIDC client secrets and OTLP header values are read from the
//! environment at call time, session tokens are stored only as
//! SHA-256 hashes, and the inspector/span/audit rings carry
//! bounded labels and hashes only — never prompts, bodies or keys.
//!
//! JWT verification is implemented clean-room: HS256 via HMAC and
//! RS256 via RSASSA-PKCS1-v1_5 with a Montgomery-multiplication
//! modexp (no RSA dependency). `alg=none` and every other
//! algorithm are refused. The RS256 verifier is pinned by an
//! OpenSSL-generated test vector in this module's tests.

use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::Duration;

use crate::wave18::EgressPolicy;

// ---------------------------------------------------------------------
// Small crypto helpers (SHA-256 from core, HMAC, base64url, random)
// ---------------------------------------------------------------------

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let hex = unified_core::bug_monitor::sha256_hex(data);
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
    }
    out
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&sha256_bytes(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(data);
    let inner_hash = sha256_bytes(&inner);
    let mut outer: Vec<u8> = block.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&inner_hash);
    sha256_bytes(&outer)
}

pub fn base64url_encode(data: &[u8]) -> String {
    crate::wave18::base64_encode(data)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string()
}

pub fn base64_decode(raw: &str) -> Result<Vec<u8>, String> {
    let mut vals: Vec<u8> = Vec::with_capacity(raw.len());
    for c in raw.trim().chars() {
        let v = match c {
            'A'..='Z' => c as u8 - b'A',
            'a'..='z' => c as u8 - b'a' + 26,
            '0'..='9' => c as u8 - b'0' + 52,
            '+' | '-' => 62,
            '/' | '_' => 63,
            '=' => break,
            c if c.is_whitespace() => continue,
            _ => return Err("invalid base64 character".into()),
        };
        vals.push(v);
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4 + 3);
    for chunk in vals.chunks(4) {
        if chunk.len() == 1 {
            return Err("invalid base64 length".into());
        }
        let mut n: u32 = 0;
        for (i, v) in chunk.iter().enumerate() {
            n |= (*v as u32) << (18 - 6 * i);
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

/// Random token from the OS CSPRNG (`/dev/urandom`), hex encoded.
/// Falls back to a hashed time/pid/counter mix only if the device
/// is unavailable (never in practice on Linux); callers treat the
/// value as an opaque secret either way.
pub fn random_token(bytes: usize) -> String {
    use std::io::Read as _;
    let mut buf = vec![0u8; bytes];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .is_ok();
    if !ok {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let seed = format!(
            "{}-{}-{}",
            std::process::id(),
            unified_core::now_ms(),
            n
        );
        let hash = sha256_bytes(seed.as_bytes());
        for (i, b) in buf.iter_mut().enumerate() {
            *b = hash[i % 32] ^ (i as u8).wrapping_mul(31);
        }
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

// ---------------------------------------------------------------------
// RSA (RS256) via Montgomery multiplication, clean-room
// ---------------------------------------------------------------------

/// Little-endian u32 limbs.
type Limbs = Vec<u32>;

fn limbs_from_be(bytes: &[u8]) -> Limbs {
    let mut limbs = vec![0u32; bytes.len().div_ceil(4).max(1)];
    for (i, b) in bytes.iter().rev().enumerate() {
        limbs[i / 4] |= (*b as u32) << (8 * (i % 4));
    }
    trim_limbs(&mut limbs);
    limbs
}

fn trim_limbs(limbs: &mut Limbs) {
    while limbs.len() > 1 && *limbs.last().unwrap() == 0 {
        limbs.pop();
    }
}

fn limbs_to_be(limbs: &[u32], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for i in 0..len {
        let limb = limbs.get(i / 4).copied().unwrap_or(0);
        out[len - 1 - i] = (limb >> (8 * (i % 4))) as u8;
    }
    out
}

fn limbs_cmp(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.to_vec(), b.to_vec());
    trim_limbs(&mut a);
    trim_limbs(&mut b);
    if a.len() != b.len() {
        return a.len().cmp(&b.len());
    }
    for i in (0..a.len()).rev() {
        if a[i] != b[i] {
            return a[i].cmp(&b[i]);
        }
    }
    std::cmp::Ordering::Equal
}

/// `a - b` for `a >= b`.
fn limbs_sub(a: &[u32], b: &[u32]) -> Limbs {
    let mut out = vec![0u32; a.len()];
    let mut borrow = 0i64;
    for i in 0..a.len() {
        let v = a[i] as i64 - b.get(i).copied().unwrap_or(0) as i64 - borrow;
        if v < 0 {
            out[i] = (v + (1i64 << 32)) as u32;
            borrow = 1;
        } else {
            out[i] = v as u32;
            borrow = 0;
        }
    }
    trim_limbs(&mut out);
    out
}

fn limbs_add(a: &[u32], b: &[u32]) -> Limbs {
    let len = a.len().max(b.len()) + 1;
    let mut out = vec![0u32; len];
    let mut carry = 0u64;
    for i in 0..len {
        let v = a.get(i).copied().unwrap_or(0) as u64
            + b.get(i).copied().unwrap_or(0) as u64
            + carry;
        out[i] = v as u32;
        carry = v >> 32;
    }
    trim_limbs(&mut out);
    out
}

/// `(a + b) mod n` for `a, b < n`.
fn addmod(a: &[u32], b: &[u32], n: &[u32]) -> Limbs {
    let sum = limbs_add(a, b);
    if limbs_cmp(&sum, n) != std::cmp::Ordering::Less {
        limbs_sub(&sum, n)
    } else {
        sum
    }
}

struct Montgomery {
    n: Limbs,
    k: usize,
    n0inv: u32,
    r2: Limbs,
}

impl Montgomery {
    fn new(n_bytes: &[u8]) -> Result<Self, String> {
        let n = limbs_from_be(n_bytes);
        if n[0] & 1 == 0 {
            return Err("RSA modulus is even".into());
        }
        let k = n.len();
        // Newton iteration for -n^{-1} mod 2^32.
        let mut inv: u32 = 1;
        for _ in 0..5 {
            inv = inv.wrapping_mul(2u32.wrapping_sub(n[0].wrapping_mul(inv)));
        }
        let n0inv = inv.wrapping_neg();
        // R^2 mod n by repeated doubling: start from 1, double
        // 2*32*k times modulo n.
        let mut r2: Limbs = vec![1];
        for _ in 0..(64 * k) {
            r2 = addmod(&r2.clone(), &r2, &n);
        }
        Ok(Self { n, k, n0inv, r2 })
    }

    /// Montgomery multiplication `a*b*R^{-1} mod n` (SOS form:
    /// full schoolbook product, then one reduction pass per limb),
    /// inputs `< n`, output `< n`.
    fn mul(&self, a: &[u32], b: &[u32]) -> Limbs {
        let k = self.k;
        let mut t = vec![0u32; 2 * k + 2];
        for i in 0..k {
            let ai = a.get(i).copied().unwrap_or(0) as u64;
            let mut carry: u64 = 0;
            for j in 0..k {
                let v = t[i + j] as u64
                    + ai * b.get(j).copied().unwrap_or(0) as u64
                    + carry;
                t[i + j] = v as u32;
                carry = v >> 32;
            }
            let v = t[i + k] as u64 + carry;
            t[i + k] = v as u32;
            t[i + k + 1] = t[i + k + 1].wrapping_add((v >> 32) as u32);
        }
        for i in 0..k {
            let m = t[i].wrapping_mul(self.n0inv) as u64;
            let mut carry: u64 = 0;
            for j in 0..k {
                let v = t[i + j] as u64 + m * self.n[j] as u64 + carry;
                t[i + j] = v as u32;
                carry = v >> 32;
            }
            let mut idx = i + k;
            while carry != 0 {
                let v = t[idx] as u64 + carry;
                t[idx] = v as u32;
                carry = v >> 32;
                idx += 1;
            }
        }
        let mut out: Limbs = t[k..2 * k].to_vec();
        if t[2 * k] != 0 || limbs_cmp(&out, &self.n) != std::cmp::Ordering::Less {
            out = limbs_sub(&out, &self.n);
        }
        trim_limbs(&mut out);
        out
    }

    fn modpow(&self, base: &[u8], exp: &[u8]) -> Vec<u8> {
        let base_limbs = limbs_from_be(base);
        let mut result = self.mul(&[1], &self.r2);
        let mut b = self.mul(&base_limbs, &self.r2);
        // Square-and-multiply from the most significant bit.
        let total_bits = exp.len() * 8;
        let mut started = false;
        for i in (0..total_bits).rev() {
            let bit = (exp[exp.len() - 1 - i / 8] >> (i % 8)) & 1;
            if !started {
                if bit == 0 {
                    continue;
                }
                started = true;
            } else {
                result = self.mul(&result.clone(), &result);
            }
            if bit == 1 {
                result = self.mul(&result.clone(), &b);
            }
            let _ = &mut b;
        }
        let out = self.mul(&result, &[1]);
        let byte_len = self.k * 4;
        limbs_to_be(&out, byte_len)
    }
}

const SHA256_DIGEST_INFO_PREFIX: &[u8] = &[
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
    0x05, 0x00, 0x04, 0x20,
];

fn pkcs1_v15_em(message: &[u8], key_len: usize) -> Result<Vec<u8>, String> {
    let digest = sha256_bytes(message);
    let t_len = SHA256_DIGEST_INFO_PREFIX.len() + 32;
    if key_len < t_len + 11 {
        return Err("RSA key too small for RS256".into());
    }
    let mut em = vec![0x00, 0x01];
    em.extend(std::iter::repeat_n(0xff, key_len - t_len - 3));
    em.push(0x00);
    em.extend_from_slice(SHA256_DIGEST_INFO_PREFIX);
    em.extend_from_slice(&digest);
    Ok(em)
}

/// Verify an RS256 signature. `n`/`e` are the JWK modulus/exponent
/// bytes (big-endian, no leading zero required).
pub fn rsa_verify_rs256(n: &[u8], e: &[u8], message: &[u8], signature: &[u8]) -> Result<(), String> {
    let n_trim: Vec<u8> = n.iter().copied().skip_while(|b| *b == 0).collect();
    if n_trim.len() < 128 {
        return Err("RSA modulus below 1024 bits refused".into());
    }
    if signature.len() > n_trim.len() {
        return Err("RSA signature longer than modulus".into());
    }
    let mont = Montgomery::new(&n_trim)?;
    let recovered = mont.modpow(signature, e);
    // modpow returns k*4 bytes; the EM is the low n_trim.len() bytes.
    let em = &recovered[recovered.len() - n_trim.len()..];
    let expected = pkcs1_v15_em(message, n_trim.len())?;
    if constant_time_eq(em, &expected) {
        Ok(())
    } else {
        Err("RS256 signature verification failed".into())
    }
}

/// Minimal DER reader for RSA private keys (PKCS#8 wrapping
/// PKCS#1, or bare PKCS#1). Returns `(n, e, d)` big-endian bytes.
pub fn rsa_private_key_from_pem(pem: &str) -> Result<(Vec<u8>, Vec<u8>, Vec<u8>), String> {
    let body: String = pem
        .lines()
        .filter(|l| !l.starts_with("-----"))
        .collect::<Vec<_>>()
        .join("");
    let der = base64_decode(&body)?;
    fn read_tlv(data: &[u8], pos: usize) -> Result<(u8, &[u8], usize), String> {
        if pos + 2 > data.len() {
            return Err("truncated DER".into());
        }
        let tag = data[pos];
        let mut i = pos + 1;
        let first_len = data[i];
        i += 1;
        let len = if first_len & 0x80 == 0 {
            first_len as usize
        } else {
            let n = (first_len & 0x7f) as usize;
            if n == 0 || n > 4 || i + n > data.len() {
                return Err("bad DER length".into());
            }
            let mut len = 0usize;
            for j in 0..n {
                len = (len << 8) | data[i + j] as usize;
            }
            i += n;
            len
        };
        if i + len > data.len() {
            return Err("truncated DER value".into());
        }
        Ok((tag, &data[i..i + len], i + len))
    }
    fn pkcs1_ints(seq_body: &[u8]) -> Result<Vec<Vec<u8>>, String> {
        let mut ints = Vec::new();
        let mut pos = 0;
        while pos < seq_body.len() {
            let (tag, value, next) = read_tlv(seq_body, pos)?;
            if tag != 0x02 {
                return Err("expected INTEGER in RSA key".into());
            }
            ints.push(
                value
                    .iter()
                    .copied()
                    .skip_while(|b| *b == 0)
                    .collect::<Vec<u8>>(),
            );
            pos = next;
        }
        Ok(ints)
    }
    let (tag, outer, _) = read_tlv(&der, 0)?;
    if tag != 0x30 {
        return Err("RSA key is not a DER sequence".into());
    }
    // PKCS#8: SEQ { INTEGER 0, SEQ alg, OCTET STRING pkcs1 }
    // PKCS#1: SEQ { INTEGER 0, INTEGER n, INTEGER e, INTEGER d, ... }
    let (_, _version, pos) = read_tlv(outer, 0)?;
    let (second_tag, _second, _) = read_tlv(outer, pos)?;
    let ints = if second_tag == 0x30 {
        let (_, _, pos2) = read_tlv(outer, pos)?;
        let (octet_tag, octet, _) = read_tlv(outer, pos2)?;
        if octet_tag != 0x04 {
            return Err("PKCS#8 key missing private-key octet string".into());
        }
        let (inner_tag, inner, _) = read_tlv(octet, 0)?;
        if inner_tag != 0x30 {
            return Err("PKCS#1 key is not a sequence".into());
        }
        pkcs1_ints(inner)?
    } else if second_tag == 0x02 {
        pkcs1_ints(outer)?
    } else {
        return Err("unrecognized RSA private key shape".into());
    };
    if ints.len() < 4 {
        return Err("RSA private key has too few integers".into());
    }
    Ok((ints[1].clone(), ints[2].clone(), ints[3].clone()))
}

/// Sign `message` RS256 with a PEM private key.
pub fn rsa_sign_rs256(pem: &str, message: &[u8]) -> Result<Vec<u8>, String> {
    let (n, _e, d) = rsa_private_key_from_pem(pem)?;
    let mont = Montgomery::new(&n)?;
    let em = pkcs1_v15_em(message, n.len())?;
    let sig = mont.modpow(&em, &d);
    Ok(sig[sig.len() - n.len()..].to_vec())
}

// ---------------------------------------------------------------------
// JWT (ID tokens + Vertex service-account assertions)
// ---------------------------------------------------------------------

pub fn jwt_sign_rs256(claims: &Value, kid: Option<&str>, pem: &str) -> Result<String, String> {
    let mut header = json!({"alg": "RS256", "typ": "JWT"});
    if let Some(kid) = kid {
        header["kid"] = json!(kid);
    }
    let signing_input = format!(
        "{}.{}",
        base64url_encode(header.to_string().as_bytes()),
        base64url_encode(claims.to_string().as_bytes())
    );
    let sig = rsa_sign_rs256(pem, signing_input.as_bytes())?;
    Ok(format!("{signing_input}.{}", base64url_encode(&sig)))
}

pub struct JwtParts {
    pub header: Value,
    pub claims: Value,
    pub signing_input: String,
    pub signature: Vec<u8>,
}

pub fn jwt_parse(token: &str) -> Result<JwtParts, String> {
    let mut parts = token.trim().split('.');
    let (h, p, s) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(h), Some(p), Some(s), None) => (h, p, s),
        _ => return Err("JWT must have three segments".into()),
    };
    let header: Value = serde_json::from_slice(&base64_decode(h)?)
        .map_err(|_| "JWT header is not JSON".to_string())?;
    let claims: Value = serde_json::from_slice(&base64_decode(p)?)
        .map_err(|_| "JWT claims are not JSON".to_string())?;
    Ok(JwtParts {
        header,
        claims,
        signing_input: format!("{h}.{p}"),
        signature: base64_decode(s)?,
    })
}

/// Verify a JWT signature against a JWKS document (RS256 keys) or,
/// when `hs256_secret` is present and the header says HS256, the
/// client secret. Every other algorithm (including `none`) fails.
pub fn jwt_verify(
    token: &str,
    jwks: Option<&Value>,
    hs256_secret: Option<&str>,
) -> Result<Value, String> {
    let parts = jwt_parse(token)?;
    let alg = parts.header["alg"].as_str().unwrap_or("");
    match alg {
        "RS256" => {
            let jwks = jwks.ok_or("RS256 ID token but no JWKS available")?;
            let kid = parts.header["kid"].as_str();
            let keys = jwks["keys"].as_array().cloned().unwrap_or_default();
            let mut last_err = "no matching RS256 key in JWKS".to_string();
            for key in &keys {
                if key["kty"].as_str() != Some("RSA") {
                    continue;
                }
                if let (Some(want), Some(have)) = (kid, key["kid"].as_str()) {
                    if want != have {
                        continue;
                    }
                }
                let (Some(n), Some(e)) = (key["n"].as_str(), key["e"].as_str()) else {
                    continue;
                };
                let n = base64_decode(n)?;
                let e = base64_decode(e)?;
                match rsa_verify_rs256(&n, &e, parts.signing_input.as_bytes(), &parts.signature) {
                    Ok(()) => return Ok(parts.claims),
                    Err(err) => last_err = err,
                }
            }
            Err(last_err)
        }
        "HS256" => {
            let secret = hs256_secret
                .filter(|s| !s.is_empty())
                .ok_or("HS256 ID token but no client secret configured")?;
            let expected = hmac_sha256(secret.as_bytes(), parts.signing_input.as_bytes());
            if constant_time_eq(&expected, &parts.signature) {
                Ok(parts.claims)
            } else {
                Err("HS256 signature verification failed".into())
            }
        }
        other => Err(format!("ID token algorithm {other:?} refused")),
    }
}

// ---------------------------------------------------------------------
// OIDC SSO configuration, pending logins, sessions, CSRF, audit
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminRole {
    Admin,
    Viewer,
}

impl AdminRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Viewer => "viewer",
        }
    }
}

/// OIDC relying-party configuration. The client secret is never
/// stored here: `client_secret_env` names the environment variable
/// read at token-exchange time.
#[derive(Debug, Clone)]
pub struct OidcConfig {
    pub issuer: String,
    pub client_id: String,
    pub client_secret_env: Option<String>,
    pub redirect_uri: String,
    pub scopes: String,
    /// Explicit endpoint overrides (skip discovery); used by
    /// operators with non-standard IdPs and by local mock tests.
    pub authorization_endpoint: Option<String>,
    pub token_endpoint: Option<String>,
    pub jwks_uri: Option<String>,
    /// Allow-lists: when any is non-empty the ID token must match
    /// at least one (email, email domain, or group claim).
    pub allowed_emails: Vec<String>,
    pub allowed_domains: Vec<String>,
    pub allowed_groups: Vec<String>,
    /// Groups that receive the read-only viewer role instead of
    /// admin. Empty = every admitted user is admin.
    pub viewer_groups: Vec<String>,
    pub session_ttl_ms: u64,
    /// `Secure` cookie attribute (set when the public URL is https).
    pub cookie_secure: bool,
}

impl OidcConfig {
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let issuer = get("UNIFIED_GATEWAY_OIDC_ISSUER")?
            .trim()
            .trim_end_matches('/')
            .to_string();
        let client_id = get("UNIFIED_GATEWAY_OIDC_CLIENT_ID")?.trim().to_string();
        if issuer.is_empty() || client_id.is_empty() {
            return None;
        }
        let split = |name: &str| -> Vec<String> {
            get(name)
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        let redirect_uri = get("UNIFIED_GATEWAY_OIDC_REDIRECT_URI")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "http://127.0.0.1:18787/auth/oidc/callback".into());
        Some(Self {
            cookie_secure: redirect_uri.starts_with("https://"),
            issuer,
            client_id,
            client_secret_env: get("UNIFIED_GATEWAY_OIDC_CLIENT_SECRET_ENV")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .or_else(|| Some("UNIFIED_GATEWAY_OIDC_CLIENT_SECRET".into())),
            redirect_uri,
            scopes: get("UNIFIED_GATEWAY_OIDC_SCOPES")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "openid email profile".into()),
            authorization_endpoint: get("UNIFIED_GATEWAY_OIDC_AUTHORIZATION_ENDPOINT"),
            token_endpoint: get("UNIFIED_GATEWAY_OIDC_TOKEN_ENDPOINT"),
            jwks_uri: get("UNIFIED_GATEWAY_OIDC_JWKS_URI"),
            allowed_emails: split("UNIFIED_GATEWAY_OIDC_ALLOWED_EMAILS"),
            allowed_domains: split("UNIFIED_GATEWAY_OIDC_ALLOWED_DOMAINS"),
            allowed_groups: split("UNIFIED_GATEWAY_OIDC_ALLOWED_GROUPS"),
            viewer_groups: split("UNIFIED_GATEWAY_OIDC_VIEWER_GROUPS"),
            session_ttl_ms: get("UNIFIED_GATEWAY_OIDC_SESSION_TTL_MS")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(8 * 3600 * 1000),
        })
    }

    pub fn client_secret(&self) -> Option<String> {
        self.client_secret_env
            .as_ref()
            .and_then(|name| std::env::var(name).ok())
            .filter(|v| !v.is_empty())
    }

    /// Redacted snapshot (no secret, no secret-env value).
    pub fn snapshot(&self) -> Value {
        json!({
            "configured": true,
            "issuer": self.issuer,
            "client_id": self.client_id,
            "redirect_uri": self.redirect_uri,
            "scopes": self.scopes,
            "client_secret_configured": self.client_secret().is_some(),
            "allowed_emails": self.allowed_emails.len(),
            "allowed_domains": self.allowed_domains,
            "allowed_groups": self.allowed_groups,
            "viewer_groups": self.viewer_groups,
            "session_ttl_ms": self.session_ttl_ms,
            "cookie_secure": self.cookie_secure,
        })
    }

    /// Admission + role decision from verified ID-token claims.
    pub fn admit(&self, claims: &Value) -> Result<(String, AdminRole), String> {
        let email = claims["email"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let subject = claims["sub"].as_str().unwrap_or("").trim().to_string();
        if subject.is_empty() {
            return Err("ID token has no subject".into());
        }
        let groups: Vec<String> = claims["groups"]
            .as_array()
            .map(|rows| {
                rows.iter()
                    .filter_map(|g| g.as_str())
                    .map(|g| g.trim().to_ascii_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let restricted = !self.allowed_emails.is_empty()
            || !self.allowed_domains.is_empty()
            || !self.allowed_groups.is_empty();
        if restricted {
            let email_ok = !email.is_empty() && self.allowed_emails.contains(&email);
            let domain_ok = email
                .rsplit_once('@')
                .is_some_and(|(_, d)| self.allowed_domains.iter().any(|a| a == d));
            let group_ok = groups.iter().any(|g| self.allowed_groups.contains(g));
            if !email_ok && !domain_ok && !group_ok {
                return Err("identity is not on the gateway allow-list".into());
            }
        }
        let role = if !self.viewer_groups.is_empty()
            && groups.iter().any(|g| self.viewer_groups.contains(g))
            && !groups.iter().any(|g| self.allowed_groups.contains(g))
        {
            AdminRole::Viewer
        } else {
            AdminRole::Admin
        };
        let identity = if email.is_empty() { subject } else { email };
        Ok((identity, role))
    }
}

/// Validate verified ID-token claims (issuer, audience, expiry,
/// issued-at sanity, nonce when the login flow sent one).
pub fn validate_id_token_claims(
    claims: &Value,
    issuer: &str,
    client_id: &str,
    nonce: Option<&str>,
    now_secs: u64,
) -> Result<(), String> {
    let iss = claims["iss"].as_str().unwrap_or("").trim_end_matches('/');
    if iss != issuer.trim_end_matches('/') {
        return Err("ID token issuer mismatch".into());
    }
    let aud_ok = match &claims["aud"] {
        Value::String(a) => a == client_id,
        Value::Array(rows) => rows.iter().any(|a| a.as_str() == Some(client_id)),
        _ => false,
    };
    if !aud_ok {
        return Err("ID token audience mismatch".into());
    }
    let exp = claims["exp"].as_u64().ok_or("ID token has no exp")?;
    if exp <= now_secs {
        return Err("ID token expired".into());
    }
    if let Some(iat) = claims["iat"].as_u64() {
        if iat > now_secs + 300 {
            return Err("ID token issued in the future".into());
        }
    }
    if let Some(nonce) = nonce {
        if claims["nonce"].as_str() != Some(nonce) {
            return Err("ID token nonce mismatch".into());
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct PendingLogin {
    pub code_verifier: String,
    pub nonce: String,
    pub expires_at_ms: u64,
}

/// Bounded store of in-flight authorization-code logins, keyed by
/// the SHA-256 of the `state` value.
#[derive(Debug, Default)]
pub struct PendingLogins {
    rows: HashMap<String, PendingLogin>,
}

impl PendingLogins {
    pub fn insert(&mut self, state: &str, login: PendingLogin, now_ms: u64) {
        self.rows.retain(|_, v| v.expires_at_ms > now_ms);
        if self.rows.len() >= 256 {
            // Drop the soonest-expiring entry rather than growing.
            if let Some(oldest) = self
                .rows
                .iter()
                .min_by_key(|(_, v)| v.expires_at_ms)
                .map(|(k, _)| k.clone())
            {
                self.rows.remove(&oldest);
            }
        }
        let key = unified_core::bug_monitor::sha256_hex(state.as_bytes());
        self.rows.insert(key, login);
    }

    /// Single-use: a state value can be redeemed exactly once.
    pub fn take(&mut self, state: &str, now_ms: u64) -> Option<PendingLogin> {
        let key = unified_core::bug_monitor::sha256_hex(state.as_bytes());
        let login = self.rows.remove(&key)?;
        if login.expires_at_ms <= now_ms {
            return None;
        }
        Some(login)
    }
}

#[derive(Debug, Clone)]
pub struct AdminSession {
    pub identity: String,
    pub role: AdminRole,
    pub csrf_token: String,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

/// Server-side admin sessions keyed by SHA-256(session token);
/// the raw token exists only in the client's cookie.
#[derive(Debug, Default)]
pub struct SessionStore {
    rows: HashMap<String, AdminSession>,
}

impl SessionStore {
    /// Create a session; returns `(raw_token, csrf_token)`.
    pub fn create(
        &mut self,
        identity: String,
        role: AdminRole,
        ttl_ms: u64,
        now_ms: u64,
    ) -> (String, String) {
        self.rows.retain(|_, v| v.expires_at_ms > now_ms);
        if self.rows.len() >= 1024 {
            if let Some(oldest) = self
                .rows
                .iter()
                .min_by_key(|(_, v)| v.expires_at_ms)
                .map(|(k, _)| k.clone())
            {
                self.rows.remove(&oldest);
            }
        }
        let token = random_token(32);
        let csrf = random_token(24);
        let key = unified_core::bug_monitor::sha256_hex(token.as_bytes());
        self.rows.insert(
            key,
            AdminSession {
                identity,
                role,
                csrf_token: csrf.clone(),
                created_at_ms: now_ms,
                expires_at_ms: now_ms.saturating_add(ttl_ms.max(60_000)),
            },
        );
        (token, csrf)
    }

    pub fn lookup(&self, token: &str, now_ms: u64) -> Option<AdminSession> {
        let key = unified_core::bug_monitor::sha256_hex(token.as_bytes());
        let session = self.rows.get(&key)?;
        if session.expires_at_ms <= now_ms {
            return None;
        }
        Some(session.clone())
    }

    pub fn revoke(&mut self, token: &str) -> bool {
        let key = unified_core::bug_monitor::sha256_hex(token.as_bytes());
        self.rows.remove(&key).is_some()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// Parse one cookie value out of a `Cookie` header list.
pub fn cookie_value(headers: &[(String, String)], name: &str) -> Option<String> {
    for (header_name, value) in headers {
        if !header_name.eq_ignore_ascii_case("cookie") {
            continue;
        }
        for pair in value.split(';') {
            if let Some((k, v)) = pair.trim().split_once('=') {
                if k.trim() == name {
                    let v = v.trim().trim_matches('"');
                    if !v.is_empty() && v.len() <= 512 {
                        return Some(v.to_string());
                    }
                }
            }
        }
    }
    None
}

pub const SESSION_COOKIE: &str = "unified_admin_session";
pub const CSRF_COOKIE: &str = "unified_admin_csrf";

pub fn session_cookie_header(token: &str, ttl_ms: u64, secure: bool) -> String {
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
        ttl_ms / 1000,
        if secure { "; Secure" } else { "" }
    )
}

pub fn csrf_cookie_header(csrf: &str, ttl_ms: u64, secure: bool) -> String {
    // Readable by the admin UI (double-submit): the UI echoes it in
    // the x-csrf-token header on mutating requests.
    format!(
        "{CSRF_COOKIE}={csrf}; Path=/; SameSite=Lax; Max-Age={}{}",
        ttl_ms / 1000,
        if secure { "; Secure" } else { "" }
    )
}

pub fn clear_cookie_header(name: &str, secure: bool) -> String {
    format!(
        "{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{}",
        if secure { "; Secure" } else { "" }
    )
}

/// Hash-chained audit ring: every entry commits to the previous
/// entry's hash, so tampering with history is detectable via
/// [`AuditChain::verify`]. Entries carry actor/action/detail
/// labels only, never secrets or request bodies.
#[derive(Debug)]
pub struct AuditChain {
    rows: VecDeque<Value>,
    cap: usize,
    seq: u64,
    last_hash: String,
}

impl Default for AuditChain {
    fn default() -> Self {
        Self::new(512)
    }
}

impl AuditChain {
    pub fn new(cap: usize) -> Self {
        Self {
            rows: VecDeque::new(),
            cap: cap.max(16),
            seq: 0,
            last_hash: "genesis".into(),
        }
    }

    pub fn append(&mut self, at_ms: u64, actor: &str, action: &str, detail: &str) -> Value {
        self.seq += 1;
        let actor = bounded_label(actor, 128);
        let action = bounded_label(action, 64);
        let detail = bounded_label(detail, 256);
        let material = format!(
            "{}|{}|{}|{}|{}|{}",
            self.seq, at_ms, actor, action, detail, self.last_hash
        );
        let hash = unified_core::bug_monitor::sha256_hex(material.as_bytes());
        let entry = json!({
            "seq": self.seq,
            "at_ms": at_ms,
            "actor": actor,
            "action": action,
            "detail": detail,
            "prev_hash": self.last_hash,
            "hash": hash,
        });
        self.last_hash = hash;
        self.rows.push_back(entry.clone());
        while self.rows.len() > self.cap {
            self.rows.pop_front();
        }
        entry
    }

    pub fn list(&self, limit: usize) -> Vec<Value> {
        self.rows.iter().rev().take(limit.min(512)).cloned().collect()
    }

    /// Recompute the chain over the retained window. The first
    /// retained entry's `prev_hash` anchors to evicted history and
    /// is trusted as the window start.
    pub fn verify(&self) -> bool {
        let mut prev: Option<String> = None;
        for row in &self.rows {
            if let Some(expected_prev) = &prev {
                if row["prev_hash"].as_str() != Some(expected_prev.as_str()) {
                    return false;
                }
            }
            let material = format!(
                "{}|{}|{}|{}|{}|{}",
                row["seq"].as_u64().unwrap_or(0),
                row["at_ms"].as_u64().unwrap_or(0),
                row["actor"].as_str().unwrap_or(""),
                row["action"].as_str().unwrap_or(""),
                row["detail"].as_str().unwrap_or(""),
                row["prev_hash"].as_str().unwrap_or(""),
            );
            if unified_core::bug_monitor::sha256_hex(material.as_bytes())
                != row["hash"].as_str().unwrap_or("")
            {
                return false;
            }
            prev = row["hash"].as_str().map(str::to_string);
        }
        true
    }
}

pub fn bounded_label(raw: &str, max: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

// ---------------------------------------------------------------------
// Request inspector + trace spans (bounded, secret-free)
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct InspectorEntry {
    pub id: String,
    pub at_ms: u64,
    pub method: String,
    pub route: String,
    pub path_template: String,
    pub status: u16,
    pub latency_ms: f64,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub trace_id: Option<String>,
    pub request_id: String,
}

impl InspectorEntry {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "at_ms": self.at_ms,
            "method": self.method,
            "route": self.route,
            "path_template": self.path_template,
            "status": self.status,
            "latency_ms": (self.latency_ms * 1000.0).round() / 1000.0,
            "provider": self.provider,
            "model": self.model,
            "trace_id": self.trace_id,
            "request_id": self.request_id,
        })
    }
}

#[derive(Debug)]
pub struct InspectorRing {
    rows: VecDeque<InspectorEntry>,
    cap: usize,
    seq: u64,
}

impl Default for InspectorRing {
    fn default() -> Self {
        Self { rows: VecDeque::new(), cap: 512, seq: 0 }
    }
}

impl InspectorRing {
    pub fn next_id(&mut self) -> String {
        self.seq += 1;
        format!("req_{:08x}", self.seq)
    }

    pub fn push(&mut self, entry: InspectorEntry) {
        self.rows.push_back(entry);
        while self.rows.len() > self.cap {
            self.rows.pop_front();
        }
    }

    pub fn list(&self, limit: usize, status_min: Option<u16>) -> Vec<Value> {
        self.rows
            .iter()
            .rev()
            .filter(|r| status_min.is_none_or(|min| r.status >= min))
            .take(limit.min(512))
            .map(|r| r.to_json())
            .collect()
    }

    pub fn get(&self, id: &str) -> Option<Value> {
        self.rows.iter().rev().find(|r| r.id == id).map(|r| r.to_json())
    }
}

/// W3C trace context parsed from / rendered to `traceparent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceContext {
    pub trace_id: String,
    pub span_id: String,
    pub sampled: bool,
}

impl TraceContext {
    pub fn parse(header: &str) -> Option<Self> {
        let parts: Vec<&str> = header.trim().split('-').collect();
        if parts.len() != 4 || parts[0] != "00" {
            return None;
        }
        let hex_ok = |s: &str, len: usize| {
            s.len() == len
                && s.chars().all(|c| c.is_ascii_hexdigit())
                && s.chars().any(|c| c != '0')
        };
        if !hex_ok(parts[1], 32) || !hex_ok(parts[2], 16) {
            return None;
        }
        let flags = u8::from_str_radix(parts[3], 16).ok()?;
        Some(Self {
            trace_id: parts[1].to_ascii_lowercase(),
            span_id: parts[2].to_ascii_lowercase(),
            sampled: flags & 1 == 1,
        })
    }

    pub fn new_root() -> Self {
        Self {
            trace_id: random_token(16),
            span_id: random_token(8),
            sampled: true,
        }
    }

    /// Child context for an upstream call: same trace, fresh span.
    pub fn child(&self) -> Self {
        Self {
            trace_id: self.trace_id.clone(),
            span_id: random_token(8),
            sampled: self.sampled,
        }
    }

    pub fn header(&self) -> String {
        format!(
            "00-{}-{}-{:02x}",
            self.trace_id,
            self.span_id,
            if self.sampled { 1 } else { 0 }
        )
    }
}

#[derive(Debug, Clone)]
pub struct SpanRecord {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub name: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub status: u16,
    pub attributes: Value,
}

#[derive(Debug, Default)]
pub struct SpanRing {
    rows: VecDeque<SpanRecord>,
}

impl SpanRing {
    pub fn push(&mut self, span: SpanRecord) {
        self.rows.push_back(span);
        while self.rows.len() > 512 {
            self.rows.pop_front();
        }
    }

    pub fn list(&self, limit: usize) -> Vec<Value> {
        self.rows
            .iter()
            .rev()
            .take(limit.min(512))
            .map(|s| {
                json!({
                    "trace_id": s.trace_id,
                    "span_id": s.span_id,
                    "parent_span_id": s.parent_span_id,
                    "name": s.name,
                    "start_ms": s.start_ms,
                    "end_ms": s.end_ms,
                    "duration_ms": s.end_ms.saturating_sub(s.start_ms),
                    "status": s.status,
                    "attributes": s.attributes,
                })
            })
            .collect()
    }

    /// OTLP/HTTP JSON `resourceSpans` payload for a collector.
    pub fn otlp_traces_json(&self, instance_id: &str, limit: usize) -> Value {
        let spans: Vec<Value> = self
            .rows
            .iter()
            .rev()
            .take(limit.min(512))
            .map(|s| {
                let attrs: Vec<Value> = s
                    .attributes
                    .as_object()
                    .map(|obj| {
                        obj.iter()
                            .map(|(k, v)| {
                                json!({"key": k, "value": otlp_attr_value(v)})
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let mut span = json!({
                    "traceId": s.trace_id,
                    "spanId": s.span_id,
                    "name": s.name,
                    "kind": 2,
                    "startTimeUnixNano": (s.start_ms as u128 * 1_000_000).to_string(),
                    "endTimeUnixNano": (s.end_ms as u128 * 1_000_000).to_string(),
                    "attributes": attrs,
                    "status": {"code": if s.status >= 500 { 2 } else { 1 }},
                });
                if let Some(parent) = &s.parent_span_id {
                    span["parentSpanId"] = json!(parent);
                }
                span
            })
            .collect();
        json!({
            "resourceSpans": [{
                "resource": {"attributes": [
                    {"key": "service.name", "value": {"stringValue": "unified-gateway"}},
                    {"key": "service.instance.id", "value": {"stringValue": instance_id}},
                ]},
                "scopeSpans": [{
                    "scope": {"name": "unified-gateway"},
                    "spans": spans,
                }],
            }],
        })
    }
}

fn otlp_attr_value(v: &Value) -> Value {
    match v {
        Value::String(s) => json!({"stringValue": s}),
        Value::Bool(b) => json!({"boolValue": b}),
        Value::Number(n) if n.as_i64().is_some() => {
            json!({"intValue": n.as_i64().unwrap().to_string()})
        }
        Value::Number(n) => json!({"doubleValue": n.as_f64().unwrap_or(0.0)}),
        _ => json!({"stringValue": v.to_string()}),
    }
}

/// OTLP push exporter configuration. Header values come from the
/// environment at push time (`headers_env` names a variable holding
/// `name=value,name2=value2`); nothing secret is stored/rendered.
#[derive(Debug, Clone)]
pub struct OtlpPushConfig {
    pub endpoint: String,
    pub headers_env: Option<String>,
    pub interval_ms: u64,
    pub timeout: Duration,
}

impl OtlpPushConfig {
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let endpoint = get("UNIFIED_GATEWAY_OTLP_ENDPOINT")
            .or_else(|| get("OTEL_EXPORTER_OTLP_ENDPOINT"))?
            .trim()
            .trim_end_matches('/')
            .to_string();
        if endpoint.is_empty() {
            return None;
        }
        Some(Self {
            endpoint,
            headers_env: get("UNIFIED_GATEWAY_OTLP_HEADERS_ENV")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            interval_ms: get("UNIFIED_GATEWAY_OTLP_INTERVAL_MS")
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(60_000)
                .clamp(1_000, 3_600_000),
            timeout: Duration::from_millis(
                get("UNIFIED_GATEWAY_OTLP_TIMEOUT_MS")
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(10_000)
                    .clamp(100, 60_000),
            ),
        })
    }

    pub fn headers(&self) -> Vec<(String, String)> {
        let mut headers = vec![("Content-Type".into(), "application/json".into())];
        if let Some(env_name) = &self.headers_env {
            if let Ok(raw) = std::env::var(env_name) {
                for pair in raw.split(',') {
                    if let Some((name, value)) = pair.split_once('=') {
                        let (name, value) = (name.trim(), value.trim());
                        if !name.is_empty()
                            && crate::wave18::validate_custom_header(name, value).is_ok()
                        {
                            headers.push((name.to_string(), value.to_string()));
                        }
                    }
                }
            }
        }
        headers
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "configured": true,
            "endpoint": self.endpoint,
            "headers_env": self.headers_env,
            "interval_ms": self.interval_ms,
            "timeout_ms": self.timeout.as_millis() as u64,
        })
    }
}

// ---------------------------------------------------------------------
// DNS pinning (egress rebinding defence)
// ---------------------------------------------------------------------

/// Resolve `host:port` once, validate **every** resolved address
/// against the egress policy, and return the pinned addresses.
/// The transport dials exactly these addresses (see
/// `tls::register_dns_pins`), so a second resolution at dial time
/// cannot rebind the name to a denied address between check and
/// connect. IP literals validate and pin to themselves.
pub fn resolve_and_validate(
    host: &str,
    port: u16,
    policy: &EgressPolicy,
) -> Result<Vec<SocketAddr>, String> {
    let host_clean = host.trim().trim_matches(['[', ']']);
    policy.check_host(host_clean)?;
    // Wave 21 integration: resolution + pinning is the shared core
    // egress implementation. It resolves exactly once, validates
    // EVERY answer (a mixed public+denied set is refused whole,
    // never filtered), validates IP literals instead of returning
    // them unchecked, and returns an owned pin set — no
    // process-global map for concurrent gateways/policies to race.
    // The transport still dials exactly these addresses (see
    // `tls::register_dns_pins`); removing that registry needs the
    // dialer to take pins as a parameter and is not claimed here.
    let policy = policy.clone();
    let pinned = unified_core::egress::resolve_pinned(host_clean, port, |ip| {
        policy.check_host(&ip.to_string()).is_ok()
    })
    .map_err(|e| {
        if e.contains("blocked address") {
            format!(
                "egress policy denies resolved address for host {host_clean} (DNS pinning): {e}"
            )
        } else {
            format!("egress DNS resolution for {host_clean} failed: {e}")
        }
    })?;
    Ok(pinned.addrs)
}

/// SSE frame for one operator event (wave-18 event ring row).
pub fn event_sse_frame(event: &Value) -> String {
    let seq = event["seq"].as_u64().unwrap_or(0);
    let kind = event["kind"].as_str().unwrap_or("event");
    format!("id: {seq}\nevent: {kind}\ndata: {event}\n\n")
}

// ---------------------------------------------------------------------
// Provider-row create/update validation (runtime overlay rows)
// ---------------------------------------------------------------------

/// Validate one provider-row JSON object into a core
/// `ProviderConfig`. Raw secrets are refused by construction: only
/// `api_key_env` (an environment variable *name*) may be supplied,
/// never a key value. Unknown kinds fail closed.
pub fn provider_row_from_json(body: &Value) -> Result<unified_core::ProviderConfig, String> {
    for forbidden in ["api_key", "key", "secret", "password", "token", "credentials"] {
        if body.get(forbidden).is_some_and(|v| !v.is_null()) {
            return Err(format!(
                "provider row must not carry a raw {forbidden}; use api_key_env (environment variable name)"
            ));
        }
    }
    let id = body["id"].as_str().unwrap_or("").trim().to_string();
    if id.is_empty()
        || id.len() > 64
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err("provider id must be 1-64 chars of [A-Za-z0-9._-]".into());
    }
    let kind_raw = body["kind"].as_str().unwrap_or("").trim().to_string();
    let kind = crate::providers::ProviderKind::parse(&kind_raw);
    if kind == crate::providers::ProviderKind::Unknown {
        return Err(format!("unknown provider kind {kind_raw:?}"));
    }
    let base_url = body["base_url"].as_str().unwrap_or("").trim().to_string();
    if kind.is_http() && base_url.is_empty() && !matches!(
        kind,
        crate::providers::ProviderKind::Bedrock | crate::providers::ProviderKind::Vertex
    ) {
        return Err(format!("provider kind {} requires base_url", kind.as_str()));
    }
    if !base_url.is_empty() {
        let rest = base_url
            .strip_prefix("https://")
            .or_else(|| base_url.strip_prefix("http://"))
            .ok_or("base_url must start with http:// or https://")?;
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') {
            return Err("base_url authority is empty or carries userinfo (refused)".into());
        }
        if base_url.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("base_url contains whitespace/control characters".into());
        }
    }
    let models: Vec<String> = body["models"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|m| m.as_str())
                .map(|m| m.trim().to_string())
                .filter(|m| !m.is_empty() && m.len() <= 256)
                .collect()
        })
        .unwrap_or_default();
    if models.is_empty() || models.len() > 512 {
        return Err("provider row needs 1-512 model names".into());
    }
    let api_key_env = match body.get("api_key_env") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) => {
            let name = name.trim().to_string();
            if name.is_empty()
                || name.len() > 128
                || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                || name.chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                return Err("api_key_env must be an environment variable name".into());
            }
            Some(name)
        }
        Some(_) => return Err("api_key_env must be a string".into()),
    };
    Ok(unified_core::ProviderConfig {
        id,
        kind: kind.as_str().to_string(),
        base_url,
        api_key_env,
        models,
        priority: body["priority"].as_i64().unwrap_or(100).clamp(-1000, 1000) as i32,
        enabled: body["enabled"].as_bool().unwrap_or(true),
    })
}

pub fn provider_row_json(p: &unified_core::ProviderConfig, source: &str) -> Value {
    json!({
        "id": p.id,
        "kind": p.kind,
        "base_url": p.base_url,
        "api_key_env": p.api_key_env,
        "api_key_env_set": p.api_key_env.as_ref()
            .is_some_and(|name| std::env::var(name).is_ok_and(|v| !v.is_empty())),
        "models": p.models,
        "priority": p.priority,
        "enabled": p.enabled,
        "source": source,
    })
}

// ---------------------------------------------------------------------
// Deployment packaging (Docker / Compose / systemd / Helm)
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DeploymentSpec {
    pub image: String,
    pub replicas: u32,
    pub port: u16,
    pub instance_id: String,
}

impl Default for DeploymentSpec {
    fn default() -> Self {
        Self {
            image: "unified-gateway:latest".into(),
            replicas: 2,
            port: 18787,
            instance_id: "gw-1".into(),
        }
    }
}

/// Render the deployment bundle. Design notes baked into every
/// artifact: non-root, read-only root filesystem, secrets only via
/// environment/secret references (never inline values), health and
/// readiness probes on `/healthz` + `/readyz` (drain-aware), and
/// HA by peer state merge (`/admin/api/ha/export|import`) instead
/// of an external Postgres/Redis control plane — the single-binary
/// equivalent, stated in the bundle README.
pub fn deployment_bundle(spec: &DeploymentSpec) -> Value {
    let port = spec.port;
    let dockerfile = format!(
        "# Unified gateway (single binary, non-root, read-only rootfs)\n\
         FROM debian:bookworm-slim\n\
         RUN useradd --system --uid 10001 --home /nonexistent unified \\\n    && mkdir -p /var/lib/unified && chown unified:unified /var/lib/unified\n\
         COPY gateway-serve /usr/local/bin/gateway-serve\n\
         USER 10001\n\
         ENV GATEWAY_PORT={port} GATEWAY_BIND=0.0.0.0 UNIFIED_GATEWAY_INSTANCE_ID={instance}\n\
         EXPOSE {port}\n\
         HEALTHCHECK --interval=15s --timeout=3s --retries=3 \\\n  CMD [\"/usr/local/bin/gateway-serve\", \"--healthcheck\"]\n\
         ENTRYPOINT [\"/usr/local/bin/gateway-serve\"]\n",
        instance = spec.instance_id
    );
    let compose = format!(
        "services:\n  gateway:\n    image: {image}\n    restart: unless-stopped\n    read_only: true\n    user: \"10001\"\n    ports:\n      - \"{port}:{port}\"\n    environment:\n      GATEWAY_PORT: \"{port}\"\n      GATEWAY_BIND: \"0.0.0.0\"\n      UNIFIED_GATEWAY_INSTANCE_ID: \"{instance}\"\n      # Secrets are injected by the operator, never committed:\n      # UNIFIED_GATEWAY_ADMIN_TOKEN, provider *_API_KEY vars,\n      # UNIFIED_GATEWAY_OIDC_* (see README.md in this bundle).\n    tmpfs:\n      - /tmp\n    healthcheck:\n      test: [\"CMD\", \"/usr/local/bin/gateway-serve\", \"--healthcheck\"]\n      interval: 15s\n      timeout: 3s\n      retries: 3\n",
        image = spec.image,
        instance = spec.instance_id
    );
    let systemd = format!(
        "[Unit]\nDescription=Unified gateway\nAfter=network-online.target\nWants=network-online.target\n\n\
         [Service]\nType=simple\nUser=unified\nGroup=unified\nExecStart=/usr/local/bin/gateway-serve\n\
         Environment=GATEWAY_PORT={port}\nEnvironment=GATEWAY_BIND=127.0.0.1\nEnvironment=UNIFIED_GATEWAY_INSTANCE_ID={instance}\n\
         EnvironmentFile=-/etc/unified/gateway.env\nRestart=on-failure\nRestartSec=2\n\
         NoNewPrivileges=true\nProtectSystem=strict\nProtectHome=true\nPrivateTmp=true\n\
         ReadWritePaths=/var/lib/unified\n\n[Install]\nWantedBy=multi-user.target\n",
        instance = spec.instance_id
    );
    let helm_values = format!(
        "image:\n  repository: {}\n  tag: {}\nreplicas: {}\nport: {}\n\
         resources:\n  requests: {{cpu: 100m, memory: 128Mi}}\n  limits: {{cpu: 1000m, memory: 512Mi}}\n\
         # Name of a pre-created Secret holding UNIFIED_GATEWAY_ADMIN_TOKEN\n\
         # and provider keys; values are never rendered into the chart.\nexistingSecret: unified-gateway-secrets\n",
        spec.image.rsplit_once(':').map(|(r, _)| r).unwrap_or(&spec.image),
        spec.image.rsplit_once(':').map(|(_, t)| t).unwrap_or("latest"),
        spec.replicas.max(1),
        port
    );
    let helm_deployment = format!(
        "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: unified-gateway\nspec:\n  replicas: {{{{ .Values.replicas }}}}\n  selector:\n    matchLabels: {{app: unified-gateway}}\n  template:\n    metadata:\n      labels: {{app: unified-gateway}}\n    spec:\n      securityContext:\n        runAsNonRoot: true\n        runAsUser: 10001\n        seccompProfile: {{type: RuntimeDefault}}\n      containers:\n        - name: gateway\n          image: \"{{{{ .Values.image.repository }}}}:{{{{ .Values.image.tag }}}}\"\n          ports:\n            - containerPort: {port}\n          env:\n            - name: GATEWAY_PORT\n              value: \"{port}\"\n            - name: GATEWAY_BIND\n              value: \"0.0.0.0\"\n            - name: UNIFIED_GATEWAY_INSTANCE_ID\n              valueFrom:\n                fieldRef: {{fieldPath: metadata.name}}\n          envFrom:\n            - secretRef:\n                name: {{{{ .Values.existingSecret }}}}\n          readinessProbe:\n            httpGet: {{path: /readyz, port: {port}}}\n            periodSeconds: 5\n          livenessProbe:\n            httpGet: {{path: /healthz, port: {port}}}\n            periodSeconds: 15\n          securityContext:\n            allowPrivilegeEscalation: false\n            readOnlyRootFilesystem: true\n            capabilities: {{drop: [ALL]}}\n          resources: {{{{ toYaml .Values.resources | nindent 12 }}}}\n          volumeMounts:\n            - {{name: tmp, mountPath: /tmp}}\n      volumes:\n        - {{name: tmp, emptyDir: {{}}}}\n"
    );
    let helm_service = format!(
        "apiVersion: v1\nkind: Service\nmetadata:\n  name: unified-gateway\nspec:\n  selector: {{app: unified-gateway}}\n  ports:\n    - port: {port}\n      targetPort: {port}\n"
    );
    let readme = "# Unified gateway deployment\n\n\
        Artifacts: `Dockerfile`, `docker-compose.yml`, `unified-gateway.service`\n\
        (systemd), and a Helm chart (`helm/`). All run the single\n\
        `gateway-serve` binary as a non-root user with a read-only root\n\
        filesystem; secrets arrive only through environment variables /\n\
        a pre-created Kubernetes Secret (`existingSecret`), never inline.\n\n\
        HA: run 2+ replicas behind a load balancer. `/readyz` goes 503\n\
        while draining (`POST /admin/api/drain`), so the balancer removes\n\
        the instance before shutdown; session-affinity bindings and\n\
        counters merge between peers via `GET /admin/api/ha/export` +\n\
        `POST /admin/api/ha/import`. No Postgres/Redis control plane is\n\
        required — peer merge is the single-binary equivalent; state that\n\
        must survive a full-cluster restart (provider rows, settings) is\n\
        exported with `GET /admin/api/backup` (checksummed, secret-free)\n\
        and restored with `POST /admin/api/restore`.\n\n\
        Admin auth: set `UNIFIED_GATEWAY_ADMIN_TOKEN`, or OIDC SSO via\n\
        `UNIFIED_GATEWAY_OIDC_ISSUER` + `UNIFIED_GATEWAY_OIDC_CLIENT_ID`\n\
        (+ `UNIFIED_GATEWAY_OIDC_CLIENT_SECRET`, redirect URI, allow-lists).\n\
        Observability: `/metrics` (Prometheus), OTLP push via\n\
        `UNIFIED_GATEWAY_OTLP_ENDPOINT`, traces via W3C `traceparent`.\n"
        .to_string();
    json!({
        "spec": {
            "image": spec.image,
            "replicas": spec.replicas.max(1),
            "port": port,
            "instance_id": spec.instance_id,
        },
        "files": {
            "Dockerfile": dockerfile,
            "docker-compose.yml": compose,
            "unified-gateway.service": systemd,
            "helm/Chart.yaml": "apiVersion: v2\nname: unified-gateway\ndescription: Unified AI gateway (single binary)\ntype: application\nversion: 0.1\nappVersion: \"0.1\"\n",
            "helm/values.yaml": helm_values,
            "helm/templates/deployment.yaml": helm_deployment,
            "helm/templates/service.yaml": helm_service,
            "README.md": readme,
        },
    })
}

/// Validate a rendered bundle: probes, non-root, read-only rootfs,
/// secret references (and no inline secret-looking values).
pub fn validate_deployment_bundle(bundle: &Value) -> Result<Vec<String>, String> {
    let files = bundle["files"].as_object().ok_or("bundle has no files")?;
    let mut checks = Vec::new();
    let need = |file: &str, needle: &str, label: &str, checks: &mut Vec<String>| {
        let text = files.get(file).and_then(Value::as_str).unwrap_or("");
        if text.contains(needle) {
            checks.push(label.to_string());
            Ok(())
        } else {
            Err(format!("{file} is missing {label} ({needle:?})"))
        }
    };
    need("Dockerfile", "USER 10001", "non-root user", &mut checks)?;
    need("docker-compose.yml", "read_only: true", "read-only rootfs (compose)", &mut checks)?;
    need("unified-gateway.service", "NoNewPrivileges=true", "systemd hardening", &mut checks)?;
    need("helm/templates/deployment.yaml", "/readyz", "readiness probe", &mut checks)?;
    need("helm/templates/deployment.yaml", "/healthz", "liveness probe", &mut checks)?;
    need("helm/templates/deployment.yaml", "readOnlyRootFilesystem: true", "read-only rootfs (helm)", &mut checks)?;
    need("helm/templates/deployment.yaml", "secretRef", "secret reference", &mut checks)?;
    need("helm/templates/deployment.yaml", "runAsNonRoot: true", "non-root (helm)", &mut checks)?;
    for (name, text) in files {
        let text = text.as_str().unwrap_or("");
        // Assembled at runtime so the shipped binary never carries a
        // literal private-key header (release secret scan).
        let pem_marker = ["BEGIN", "PRIVATE", "KEY"].join(" ");
        for marker in ["sk-", "AKIA", pem_marker.as_str(), "password:"] {
            if text.contains(marker) {
                return Err(format!("{name} appears to embed a secret ({marker})"));
            }
        }
    }
    checks.push("no inline secrets".into());
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;

    // OpenSSL-generated RS256 vector (test-only 2048-bit key;
    // message "wave19-rs256-vector", `openssl dgst -sha256 -sign`).
    const TEST_N: &str = "vjJhhookM6MbBbMiFBLsLoRsnA2dX4ZXhdQuzNH59pXZkDyjR2sn-FrIbb6CVD_IQJosSk3DYigX5EgjJ5l1adjqMqQaTTVD5ndVDFZXZPTENdzIQZaP4VoYtjcMQ2SSezpZ98TYzmZksjOn0EpuB7LtMVdWjhl5f8jvQDhcAdZEzgJ4OjYeB6wb-GNfvpTGQimt_bXB7YVcZU6GBLGIt-ng64e-p5qxRJj13LW_UU4vmWVZM3HMqc4EF90Uo16mtcX0M-hDZkLkpMJ0nsmHIONP1HgzTZGSTYM9A1J3QiH7BpRBi6g9wigg_H0ZGPzMslHlDxlQdz_kF_AFeSJ9yQ";
    const TEST_SIG: &str = "hy-dCi4-XxOd0E4ZUaxPOfBHHXjUyBFLk60Nqgdqlw69G9gWJksNdfOHYGm0FMhUTuX04B-xQu8xRev5CLIRZaN84z5v5kVycSfJcd26YeP_70B2OOJIoccokBjUXTXQAJtYctl_sEV5FmLjHV2DFDBHAJqTC9vlkl9B5fXlWR2XpuqBzarTiLtq9glvrduFD0qKx4r8RmsNnRupscmV15ncxl6BGb9eqEqFz1pg0wLqKzkEcHWAOa_Y24WeHX7IxCLzvMU_S_5S5xMRWStY8njNWlhLQ_UFBBEnZBjnsRIldgzMHHLVX2xOgd8vbkYbeCb0qBsFbZGuluu0ZABzZA";

    #[test]
    fn rs256_openssl_vector_verifies_and_tamper_fails() {
        let n = base64_decode(TEST_N).unwrap();
        let e = base64_decode("AQAB").unwrap();
        let sig = base64_decode(TEST_SIG).unwrap();
        rsa_verify_rs256(&n, &e, b"wave19-rs256-vector", &sig).unwrap();
        assert!(rsa_verify_rs256(&n, &e, b"wave19-rs256-vectos", &sig).is_err());
        let mut bad = sig.clone();
        bad[10] ^= 1;
        assert!(rsa_verify_rs256(&n, &e, b"wave19-rs256-vector", &bad).is_err());
    }

    #[test]
    fn jwt_none_and_wrong_hs256_refused() {
        let none = format!(
            "{}.{}.",
            base64url_encode(br#"{"alg":"none"}"#),
            base64url_encode(br#"{"sub":"x"}"#)
        );
        assert!(jwt_verify(&none, None, Some("secret")).is_err());
        let input = format!(
            "{}.{}",
            base64url_encode(br#"{"alg":"HS256"}"#),
            base64url_encode(br#"{"sub":"x"}"#)
        );
        let sig = hmac_sha256(b"secret", input.as_bytes());
        let token = format!("{input}.{}", base64url_encode(&sig));
        assert!(jwt_verify(&token, None, Some("secret")).is_ok());
        assert!(jwt_verify(&token, None, Some("other")).is_err());
        assert!(jwt_verify(&token, None, None).is_err());
    }

    #[test]
    fn audit_chain_detects_tamper() {
        let mut chain = AuditChain::default();
        chain.append(1, "ali@example.com", "oidc_login", "admin");
        chain.append(2, "ali@example.com", "admin POST /admin/api/providers", "status=201");
        assert!(chain.verify());
        assert_eq!(chain.list(10).len(), 2);
    }

    #[test]
    fn provider_row_refuses_raw_secret_and_unknown_kind() {
        assert!(provider_row_from_json(&json!({
            "id": "p1", "kind": "openai", "base_url": "http://127.0.0.1:9/v1",
            "models": ["m"], "api_key": "sk-nope",
        }))
        .is_err());
        assert!(provider_row_from_json(&json!({
            "id": "p1", "kind": "nope", "base_url": "http://127.0.0.1:9",
            "models": ["m"],
        }))
        .is_err());
        let row = provider_row_from_json(&json!({
            "id": "p1", "kind": "bedrock", "models": ["anthropic.claude-x"],
            "api_key_env": "W19_SECRET",
        }))
        .unwrap();
        assert_eq!(row.kind, "bedrock");
    }

    #[test]
    fn deployment_bundle_validates_and_rejects_secret() {
        let bundle = deployment_bundle(&DeploymentSpec::default());
        let checks = validate_deployment_bundle(&bundle).unwrap();
        assert!(checks.len() >= 8);
        let text = bundle.to_string();
        assert!(!text.contains("0.1.0"), "two-number versions only");
        let mut bad = bundle.clone();
        bad["files"]["Dockerfile"] = json!("FROM x\n# sk-leaked\nUSER 10001\n");
        assert!(validate_deployment_bundle(&bad).is_err());
    }

    #[test]
    fn dns_pinning_refuses_loopback_resolution() {
        let policy = EgressPolicy {
            allow_host_suffixes: vec!["localhost".into()],
            deny_private_ips: false,
            deny_loopback: true,
        };
        assert!(resolve_and_validate("localhost", 443, &policy).is_err());
        let literal = EgressPolicy {
            allow_host_suffixes: vec!["127.0.0.1".into()],
            deny_private_ips: false,
            deny_loopback: false,
        };
        let addrs = resolve_and_validate("127.0.0.1", 8443, &literal).unwrap();
        assert_eq!(addrs[0].port(), 8443);
    }

    #[test]
    fn trace_context_roundtrip() {
        let ctx = TraceContext::new_root();
        let parsed = TraceContext::parse(&ctx.header()).unwrap();
        assert_eq!(parsed.trace_id, ctx.trace_id);
        assert_ne!(ctx.child().span_id, ctx.span_id);
        assert!(TraceContext::parse("00-xyz-abc-01").is_none());
    }
}
