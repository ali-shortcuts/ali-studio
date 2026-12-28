//! Companion extension authentication (wave 6, lane E).
//!
//! Threat model (SECURITY-AUDIT-WAVE5 H2): the companion extension
//! polls `http://127.0.0.1:17321`. Loopback is not an auth boundary:
//! any local process can squat the port or call the endpoint, and a
//! malicious website can fire simple cross-origin POSTs at it. So the
//! channel is authenticated with a per-install pairing code:
//!
//! - The binary generates a 160-bit code from the OS CSPRNG, shows it
//!   ONCE (at first creation and at rotation), and stores only its
//!   SHA-256 hash in `<data_dir>/companion-auth.json` (0600 on Unix).
//!   The code itself is never written to disk, logs, or bugs.jsonl;
//!   `Debug` output is redacted. Losing the code means rotating it.
//! - Ali enters the code once in the extension popup; it lives in
//!   `chrome.storage.local` and rides every poll/report as
//!   `X-Companion-Token`. The extension refuses to poll/report at all
//!   without one (fail closed, no unauthenticated fallback).
//! - Server side, every companion request must present the token;
//!   comparison is over SHA-256 digests with a constant-time compare.
//!   Repeated failures lock the endpoint briefly (429).
//! - `Host` must be a loopback name for the bound port (DNS-rebinding
//!   guard). `Origin`, when present, must be an extension origin
//!   (`chrome-extension://<id>` / `moz-extension://<id>`); web origins
//!   are rejected, which also kills simple cross-origin POSTs.
//!   `Sec-Fetch-Site: cross-site` is rejected when present.
//! - Extension-id binding (TOFU): the first authenticated request
//!   that carries an extension `Origin` binds that extension id;
//!   later requests from a different extension id are rejected.
//!   Rotation/revocation clears the binding. Requests with no
//!   `Origin` (e.g. local curl with the token) are allowed: the token
//!   is the credential, the id binding is defence in depth. Note the
//!   honest limit: a local process that squats port 17321 *before*
//!   the tool starts still receives whatever the extension sends it;
//!   auth stops others calling the real endpoint and stops a squatter
//!   being obeyed only insofar as the extension now validates command
//!   URLs against the 8-site allowlist (see companion/background.js).
//! - Revocation: `revoke()` deletes the hash and marks the file
//!   revoked — every request then fails 401 until `rotate()` issues a
//!   fresh code. Rotation invalidates the old code immediately.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Header carrying the pairing code on every companion request.
pub const TOKEN_HEADER: &str = "x-companion-token";
/// Auth state file inside the data dir (hash only, never the code).
pub const AUTH_FILE: &str = "companion-auth.json";
const MAX_FAILURES: u32 = 10;
const LOCKOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthRejection {
    pub status: u16,
    /// Stable machine code; never contains the presented token.
    pub code: &'static str,
}

impl AuthRejection {
    fn new(status: u16, code: &'static str) -> Self {
        Self { status, code }
    }
}

/// SHA-256 (FIPS 180-4), hand-written: the workspace has no crypto
/// dependency and the token hash must not need one.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// Constant-time equality over equal-length byte strings. Length
/// itself is not secret here (digests are fixed-size).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn os_random(buf: &mut [u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut f = std::fs::File::open("/dev/urandom")
            .map_err(|e| format!("companion auth: no OS randomness: {e}"))?;
        f.read_exact(buf)
            .map_err(|e| format!("companion auth: OS randomness failed: {e}"))
    }
    #[cfg(windows)]
    {
        // BCryptGenRandom with the system-preferred RNG; fail closed
        // on any error — never fall back to time/pid-derived bytes.
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(
                alg: *mut std::ffi::c_void,
                buf: *mut u8,
                len: u32,
                flags: u32,
            ) -> i32;
        }
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status != 0 {
            return Err(format!("companion auth: BCryptGenRandom failed: {status:#x}"));
        }
        Ok(())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = buf;
        Err("companion auth: no OS randomness source on this platform".to_string())
    }
}

/// Crockford base32 (no I/L/O/U), grouped in 4s: `XXXX-XXXX-…`.
/// 20 random bytes = 160 bits = 32 chars = 8 groups.
fn format_code(bytes: &[u8; 20]) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut chars = String::with_capacity(39);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    let mut emitted = 0usize;
    for &byte in bytes.iter() {
        acc = (acc << 8) | byte as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            if emitted > 0 && emitted % 4 == 0 {
                chars.push('-');
            }
            chars.push(ALPHABET[((acc >> bits) & 0x1f) as usize] as char);
            emitted += 1;
        }
    }
    chars
}

/// Canonical form for hashing/comparing: uppercase, separators
/// stripped, look-alikes folded (O→0, I/L→1). Anything else is kept
/// as-is, so a wrong code simply hashes differently.
pub fn normalize_code(presented: &str) -> String {
    presented
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredAuth {
    version: u32,
    /// Hex SHA-256 of the normalized pairing code; None when revoked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token_sha256: Option<String>,
    #[serde(default)]
    revoked: bool,
    /// TOFU-bound extension id (from the first authenticated Origin).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bound_extension_id: Option<String>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    // Byte-wise: a corrupt stored hash with multi-byte characters
    // must fail closed, not panic on a char-boundary slice.
    let bytes = s.as_bytes();
    if bytes.len() % 2 != 0 {
        return None;
    }
    bytes
        .chunks_exact(2)
        .map(|pair| {
            let text = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(text, 16).ok()
        })
        .collect()
}

/// Server-side companion auth state. Holds only the code's hash.
pub struct CompanionAuth {
    path: PathBuf,
    stored: StoredAuth,
    failures: u32,
    locked_until: Option<Instant>,
    /// Hash of the state file as last seen/written by this process,
    /// so an external `pair rotate|revoke` takes effect on a running
    /// server without a restart (content compare, not mtime: polls
    /// are ~30 s apart and the file is tiny).
    seen_state_hash: Option<[u8; 32]>,
}

impl std::fmt::Debug for CompanionAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Redacted by construction: no hash, no code, ever.
        f.debug_struct("CompanionAuth")
            .field("paired", &self.stored.token_sha256.is_some())
            .field("revoked", &self.stored.revoked)
            .field("bound_extension", &self.stored.bound_extension_id.is_some())
            .finish()
    }
}

impl CompanionAuth {
    pub fn path_in(data_dir: &Path) -> PathBuf {
        data_dir.join(AUTH_FILE)
    }

    /// Load existing state, or create a fresh pairing code on first
    /// run. Returns the code to show Ali exactly once when (and only
    /// when) it was just generated; `None` when a code already exists
    /// or pairing was revoked (rotate to issue a new one).
    pub fn load_or_create(data_dir: &Path) -> Result<(Self, Option<String>), String> {
        let path = Self::path_in(data_dir);
        if path.exists() {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("companion auth: cannot read {}: {e}", path.display()))?;
            let stored: StoredAuth = serde_json::from_str(&text)
                .map_err(|_| "companion auth: state file is corrupt; rotate to re-pair".to_string())?;
            let seen_state_hash = std::fs::read(&path).ok().map(|b| sha256(&b));
            return Ok((
                Self { path, stored, failures: 0, locked_until: None, seen_state_hash },
                None,
            ));
        }
        let mut auth = Self {
            path,
            stored: StoredAuth {
                version: 1,
                token_sha256: None,
                revoked: false,
                bound_extension_id: None,
            },
            failures: 0,
            locked_until: None,
            seen_state_hash: None,
        };
        let code = auth.issue_new_code()?;
        Ok((auth, Some(code)))
    }

    /// Load without creating (status/revoke/rotate on a fresh install
    /// behave like load_or_create for rotate, empty for the rest).
    pub fn load(data_dir: &Path) -> Result<Option<Self>, String> {
        let path = Self::path_in(data_dir);
        if !path.exists() {
            return Ok(None);
        }
        let (auth, _) = Self::load_or_create(data_dir)?;
        Ok(Some(auth))
    }

    fn issue_new_code(&mut self) -> Result<String, String> {
        let mut bytes = [0u8; 20];
        os_random(&mut bytes)?;
        let code = format_code(&bytes);
        self.stored.token_sha256 = Some(hex(&sha256(normalize_code(&code).as_bytes())));
        self.stored.revoked = false;
        self.stored.bound_extension_id = None;
        self.failures = 0;
        self.locked_until = None;
        self.persist()?;
        Ok(code)
    }

    /// Rotate: old code dies immediately, binding cleared, new code
    /// returned for one-time display.
    pub fn rotate(&mut self) -> Result<String, String> {
        self.issue_new_code()
    }

    /// Revoke: no code is accepted until a later rotation.
    pub fn revoke(&mut self) -> Result<(), String> {
        self.stored.token_sha256 = None;
        self.stored.revoked = true;
        self.stored.bound_extension_id = None;
        self.persist()
    }

    pub fn is_paired(&self) -> bool {
        self.stored.token_sha256.is_some() && !self.stored.revoked
    }

    pub fn is_revoked(&self) -> bool {
        self.stored.revoked
    }

    pub fn bound_extension_id(&self) -> Option<&str> {
        self.stored.bound_extension_id.as_deref()
    }

    fn persist(&mut self) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("companion auth: cannot create data dir: {e}"))?;
        }
        let text = serde_json::to_string_pretty(&self.stored)
            .map_err(|e| format!("companion auth: serialize failed: {e}"))?;
        let tmp = self.path.with_extension("json.tmp");
        write_private(&tmp, text.as_bytes())?;
        std::fs::rename(&tmp, &self.path)
            .map_err(|e| format!("companion auth: cannot store state: {e}"))?;
        self.seen_state_hash = std::fs::read(&self.path).ok().map(|b| sha256(&b));
        Ok(())
    }

    /// Pick up an external rotate/revoke (separate CLI process)
    /// without restarting the server. Corrupt/unreadable state
    /// fails closed: pairing is treated as revoked.
    fn reload_if_changed(&mut self) {
        let Ok(bytes) = std::fs::read(&self.path) else {
            if self.seen_state_hash.is_some() {
                // State file deleted under a running server: fail closed.
                self.seen_state_hash = None;
                self.stored.token_sha256 = None;
                self.stored.revoked = true;
                self.stored.bound_extension_id = None;
            }
            return;
        };
        let hash = sha256(&bytes);
        if Some(hash) == self.seen_state_hash {
            return;
        }
        self.seen_state_hash = Some(hash);
        match serde_json::from_slice::<StoredAuth>(&bytes) {
            Ok(stored) => self.stored = stored,
            Err(_) => {
                self.stored.token_sha256 = None;
                self.stored.revoked = true;
                self.stored.bound_extension_id = None;
            }
        }
    }

    /// Verify one companion request. `headers` are (lowercased name,
    /// value) pairs; `bound_port` is the port the server listens on.
    /// On success, a first-seen extension id is bound (TOFU) and
    /// persisted. The presented token is never logged or echoed.
    pub fn verify(
        &mut self,
        headers: &[(String, String)],
        bound_port: u16,
    ) -> Result<(), AuthRejection> {
        self.reload_if_changed();
        // Duplicate auth-relevant headers are ambiguous (which
        // token/host did the sender mean?): refuse, never pick one.
        for name in ["host", TOKEN_HEADER, "origin", "sec-fetch-site"] {
            if headers.iter().filter(|(n, _)| n == name).count() > 1 {
                return Err(AuthRejection::new(403, "duplicate_header"));
            }
        }
        let get = |name: &str| {
            headers
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.trim().to_string())
        };

        // Host allowlist: DNS-rebinding guard.
        match get("host") {
            Some(host) if host_is_loopback(&host, bound_port) => {}
            _ => return Err(AuthRejection::new(403, "bad_host")),
        }
        // A browser page must never be able to call this endpoint.
        if let Some(site) = get("sec-fetch-site") {
            if site.eq_ignore_ascii_case("cross-site") {
                return Err(AuthRejection::new(403, "cross_site"));
            }
        }
        let origin_ext_id = match get("origin") {
            None => None,
            Some(origin) => match extension_id_of_origin(&origin) {
                Some(id) => Some(id),
                None => return Err(AuthRejection::new(403, "bad_origin")),
            },
        };

        if let Some(until) = self.locked_until {
            if Instant::now() < until {
                return Err(AuthRejection::new(429, "locked_out"));
            }
            self.locked_until = None;
            self.failures = 0;
        }

        let Some(stored_hash) = self
            .stored
            .token_sha256
            .as_deref()
            .filter(|_| !self.stored.revoked)
            .and_then(unhex)
        else {
            return Err(AuthRejection::new(401, "not_paired"));
        };

        let presented = get(TOKEN_HEADER).unwrap_or_default();
        // A pairing code is 39 chars; anything far longer is not
        // one and must not be hashed/copied unbounded.
        if presented.len() > 128 {
            self.failures += 1;
            if self.failures >= MAX_FAILURES {
                self.locked_until = Some(Instant::now() + LOCKOUT);
                self.failures = 0;
            }
            return Err(AuthRejection::new(401, "bad_token"));
        }
        let presented_hash = sha256(normalize_code(&presented).as_bytes());
        if presented.is_empty() || !ct_eq(&presented_hash, &stored_hash) {
            self.failures += 1;
            if self.failures >= MAX_FAILURES {
                self.locked_until = Some(Instant::now() + LOCKOUT);
                self.failures = 0;
            }
            return Err(AuthRejection::new(401, "bad_token"));
        }

        // Token is right; now the extension-id binding.
        if let Some(ext_id) = origin_ext_id {
            match &self.stored.bound_extension_id {
                None => {
                    self.stored.bound_extension_id = Some(ext_id);
                    // Binding persistence failure must not fail an
                    // otherwise authenticated request, but surface it
                    // next time by leaving the in-memory binding set.
                    let _ = self.persist();
                }
                Some(bound) if *bound != ext_id => {
                    return Err(AuthRejection::new(403, "extension_mismatch"));
                }
                _ => {}
            }
        }
        self.failures = 0;
        Ok(())
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    // Remove any stale tmp file first: a pre-existing file keeps
    // its old permissions (and a planted symlink would redirect
    // the write), so the state file must be created fresh.
    let _ = std::fs::remove_file(path);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(path)
        .map_err(|e| format!("companion auth: cannot write state: {e}"))?;
    f.write_all(bytes)
        .map_err(|e| format!("companion auth: cannot write state: {e}"))
}

/// `127.0.0.1:<port>`, `localhost:<port>` or `[::1]:<port>` only.
pub fn host_is_loopback(host: &str, bound_port: u16) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let port_suffix = format!(":{bound_port}");
    let Some(name) = host.strip_suffix(&port_suffix) else {
        return false;
    };
    matches!(name, "127.0.0.1" | "localhost" | "[::1]")
}

/// Extension id from a `chrome-extension://<id>` /
/// `moz-extension://<id>` Origin; None for anything else (including
/// every web origin and the literal `null`).
pub fn extension_id_of_origin(origin: &str) -> Option<String> {
    let origin = origin.trim();
    let rest = origin
        .strip_prefix("chrome-extension://")
        .or_else(|| origin.strip_prefix("moz-extension://"))?;
    let id = rest.split('/').next()?;
    if id.len() >= 16
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        Some(id.to_ascii_lowercase())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unified-companion-auth-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn headers(token: Option<&str>) -> Vec<(String, String)> {
        let mut h = vec![("host".to_string(), "127.0.0.1:17321".to_string())];
        if let Some(t) = token {
            h.push((TOKEN_HEADER.to_string(), t.to_string()));
        }
        h
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(&[b'a'; 1000])),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
    }

    #[test]
    fn code_format_and_normalization() {
        let code = format_code(&[0u8; 20]);
        assert_eq!(code, "0000-0000-0000-0000-0000-0000-0000-0000");
        assert_eq!(normalize_code(" abcd-efgh "), "ABCDEFGH");
        assert_eq!(normalize_code("oil"), "011");
    }

    #[test]
    fn pairing_lifecycle_and_no_code_on_disk() {
        let dir = temp_dir("lifecycle");
        let (mut auth, code) = CompanionAuth::load_or_create(&dir).unwrap();
        let code = code.expect("first run issues a code");
        assert_eq!(code.len(), 39);
        assert!(auth.is_paired());

        // The code itself is nowhere on disk or in Debug output.
        let on_disk = std::fs::read_to_string(CompanionAuth::path_in(&dir)).unwrap();
        assert!(!on_disk.contains(&code));
        assert!(!on_disk.contains(&normalize_code(&code)));
        assert!(!format!("{auth:?}").contains(&normalize_code(&code)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(CompanionAuth::path_in(&dir))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // Correct code (any grouping/case) passes; wrong/missing fail.
        assert!(auth.verify(&headers(Some(&code)), 17321).is_ok());
        assert!(auth
            .verify(&headers(Some(&normalize_code(&code).to_lowercase())), 17321)
            .is_ok());
        assert_eq!(
            auth.verify(&headers(Some("AAAA-AAAA")), 17321).unwrap_err().code,
            "bad_token"
        );
        assert_eq!(
            auth.verify(&headers(None), 17321).unwrap_err().status,
            401
        );

        // Second load: no new code shown, same code still works.
        let (mut auth2, code2) = CompanionAuth::load_or_create(&dir).unwrap();
        assert!(code2.is_none());
        assert!(auth2.verify(&headers(Some(&code)), 17321).is_ok());

        // Rotation kills the old code immediately.
        let new_code = auth2.rotate().unwrap();
        assert_ne!(new_code, code);
        assert!(auth2.verify(&headers(Some(&code)), 17321).is_err());
        assert!(auth2.verify(&headers(Some(&new_code)), 17321).is_ok());

        // Revocation rejects everything until rotation.
        auth2.revoke().unwrap();
        assert_eq!(
            auth2.verify(&headers(Some(&new_code)), 17321).unwrap_err().code,
            "not_paired"
        );
        let (mut auth3, shown) = CompanionAuth::load_or_create(&dir).unwrap();
        assert!(shown.is_none(), "revoked state must not auto-issue");
        assert!(auth3.verify(&headers(Some(&new_code)), 17321).is_err());
        let revived = auth3.rotate().unwrap();
        assert!(auth3.verify(&headers(Some(&revived)), 17321).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_origin_and_extension_binding() {
        let dir = temp_dir("origin");
        let (mut auth, code) = CompanionAuth::load_or_create(&dir).unwrap();
        let code = code.unwrap();
        let ext = "abcdefghijklmnopabcdefghijklmnop";

        // Web origin / rebound host / cross-site fetch: rejected even
        // with the right token.
        let mut h = headers(Some(&code));
        h.push(("origin".into(), "https://evil.example".into()));
        assert_eq!(auth.verify(&h, 17321).unwrap_err().code, "bad_origin");
        let mut h = headers(Some(&code));
        h[0].1 = "evil.example:17321".into();
        assert_eq!(auth.verify(&h, 17321).unwrap_err().code, "bad_host");
        let mut h = headers(Some(&code));
        h[0].1 = "127.0.0.1:9999".into();
        assert_eq!(auth.verify(&h, 17321).unwrap_err().code, "bad_host");
        let mut h = headers(Some(&code));
        h.push(("sec-fetch-site".into(), "cross-site".into()));
        assert_eq!(auth.verify(&h, 17321).unwrap_err().code, "cross_site");

        // First extension origin binds (TOFU) and persists.
        let mut h = headers(Some(&code));
        h.push(("origin".into(), format!("chrome-extension://{ext}")));
        assert!(auth.verify(&h, 17321).is_ok());
        assert_eq!(auth.bound_extension_id(), Some(ext));
        let (mut auth2, _) = CompanionAuth::load_or_create(&dir).unwrap();
        assert_eq!(auth2.bound_extension_id(), Some(ext));
        assert!(auth2.verify(&h, 17321).is_ok());

        // A different extension id is rejected; no-Origin (curl with
        // token) still works; rotation clears the binding.
        let mut h = headers(Some(&code));
        h.push((
            "origin".into(),
            "chrome-extension://ponmlkjihgfedcbaponmlkjihgfedcba".into(),
        ));
        assert_eq!(
            auth2.verify(&h, 17321).unwrap_err().code,
            "extension_mismatch"
        );
        assert!(auth2.verify(&headers(Some(&code)), 17321).is_ok());
        auth2.rotate().unwrap();
        assert_eq!(auth2.bound_extension_id(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_rotate_and_revoke_apply_without_restart() {
        let dir = temp_dir("external");
        let (mut server_auth, code) = CompanionAuth::load_or_create(&dir).unwrap();
        let code = code.unwrap();
        assert!(server_auth.verify(&headers(Some(&code)), 17321).is_ok());
        // A separate process rotates; the running server must obey.
        let (mut cli_auth, _) = CompanionAuth::load_or_create(&dir).unwrap();
        let new_code = cli_auth.rotate().unwrap();
        assert!(server_auth.verify(&headers(Some(&code)), 17321).is_err());
        assert!(server_auth.verify(&headers(Some(&new_code)), 17321).is_ok());
        cli_auth.revoke().unwrap();
        assert_eq!(
            server_auth.verify(&headers(Some(&new_code)), 17321).unwrap_err().code,
            "not_paired"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lockout_after_repeated_failures() {
        let dir = temp_dir("lockout");
        let (mut auth, code) = CompanionAuth::load_or_create(&dir).unwrap();
        let code = code.unwrap();
        for _ in 0..MAX_FAILURES {
            assert_eq!(
                auth.verify(&headers(Some("WRONG-WRONG")), 17321)
                    .unwrap_err()
                    .status,
                401
            );
        }
        // Even the right code is refused during lockout.
        assert_eq!(
            auth.verify(&headers(Some(&code)), 17321).unwrap_err().status,
            429
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
