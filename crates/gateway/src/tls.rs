//! HTTPS for the gateway, native Rust (rustls + ring, no OpenSSL).
//!
//! Inbound: the same OpenAI/Anthropic endpoints served over TLS, either with
//! a real certificate/key pair from PEM files (`tls.cert_path` /
//! `tls.key_path`) or with an ephemeral self-signed certificate generated at
//! startup (`tls.self_signed`, via rcgen) for local development.
//!
//! Outbound: provider calls to `https://` base URLs through a rustls client
//! that verifies against the public web roots (webpki-roots) plus an
//! optional private CA (`tls.ca_cert_path`). Verification is never disabled:
//! a self-signed upstream only works when its CA/cert is configured there.
//! Plain `http://` provider calls are made here too (not via core's lean
//! client) so both schemes return the full response — status, headers and
//! body ([`HttpResponse`]) — and the gateway can honour an upstream
//! `Retry-After` / `Content-Type: text/event-stream` instead of dropping
//! the headers on the floor.
//!
//! Outbound HTTP/2 (wave 10): the provider client offers ALPN
//! `h2, http/1.1` ([`ALPN_PROTOCOLS_H2`]) on every `https://` call —
//! buffered ([`https_request_with_headers`]) and streaming
//! ([`open_https_stream`], used by `streaming::open_upstream_stream`).
//! When the provider negotiates `h2` the request/response run over real
//! HTTP/2 (the same `h2` engine as the inbound transport; streaming
//! bodies are forwarded frame by frame, never buffered whole); when it
//! negotiates `http/1.1` — or no ALPN at all — the exact previous
//! HTTP/1.1 wire form is used. If a provider negotiates `h2` but the
//! HTTP/2 handshake then fails *before any request bytes are sent*, the
//! call is retried once on a fresh connection offering only
//! `http/1.1` (safe: nothing was submitted; a failure after the request
//! is sent is never retried, so a POST is never duplicated).
//! [`http_or_https_request_negotiated`] and [`HttpsStream::protocol`]
//! report which protocol actually carried the call. Plain `http://`
//! providers stay HTTP/1.1 (no h2c prior-knowledge guessing against a
//! provider that may not speak it).
//!
//! mTLS (wave 6): optional client-certificate verification against a
//! local/private CA, off by default ([`MtlsConfig`]). When a client CA is
//! configured the server requests a client certificate during the
//! handshake and verifies it with rustls' `WebPkiClientVerifier`;
//! `require_client_cert` decides whether a client presenting no
//! certificate is rejected (true) or allowed through anonymously while a
//! presented-but-invalid certificate is still rejected (false).
//! [`generate_mtls_bundle`] mints a local CA + server leaf + client leaf
//! in one go for local use; operators with their own CA just point
//! `client_ca_path` at its PEM.
//!
//! HTTP/2 (wave 9, implemented): [`serve_tls_connection`] terminates TLS
//! via tokio-rustls over the same rustls/ring configs, negotiates ALPN
//! `h2` (preferred) or `http/1.1`, and speaks real HTTP/2 (the `h2`
//! crate: HPACK, multiplexing, flow control, SETTINGS) when `h2` wins.
//! [`serve_h2c_connection`] does the same cleartext with prior knowledge
//! (`curl --http2-prior-knowledge`). Routing/admin/host-gate/SSE logic
//! is *not* rewritten: both transports translate each request into the
//! HTTP/1.1 wire form the existing synchronous handler
//! (`handle_conn<S: Read + Write>` in the `unified` binary) already
//! parses, run that handler unchanged on a blocking thread behind an
//! in-memory pipe, and stream its response head/body back out frame by
//! frame — so incremental SSE, `Retry-After`, tool calls and structured
//! errors behave identically on HTTP/1.1 and HTTP/2, and a client
//! disconnect surfaces to the handler as a write error (which is what
//! cancels the upstream request on the streaming path). The `:authority`
//! pseudo-header is presented to the handler as `Host`, so the loopback
//! host gate applies unchanged.
//!
//! ALPN honesty: the legacy configs ([`server_config`],
//! [`server_config_from_pem`]) still advertise exactly `http/1.1`
//! ([`ALPN_PROTOCOLS`]), because the `unified` binary's current accept
//! loop feeds the TLS stream straight to the HTTP/1.1 handler —
//! promising `h2` there would break `curl --http2` clients. The h2
//! configs ([`server_config_h2_with_mtls`],
//! [`server_config_from_pem_h2`]) advertise `h2, http/1.1`
//! ([`ALPN_PROTOCOLS_H2`]) and must be paired with
//! [`serve_tls_connection`]. Coordinator wiring (one accept-loop change
//! in the `unified` binary): build the config with
//! `server_config_h2_with_mtls`, then per accepted socket call
//! `serve_tls_connection(stream, config, handler)` where `handler` is
//! `Arc::new(move |s: &mut dyn tls::ReadWrite|
//! handle_conn(s, &gw, &cfg, &admin))` (clones captured per connection
//! or shared behind `Arc`s). Until that wiring lands, inbound HTTP/2
//! is proven against this transport API, not yet on the shipped
//! binary's port. (Outbound HTTP/2 needs no such wiring: it is inside
//! the provider client the gateway already calls.)

use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, Ia5String, IsCa, KeyPair, KeyUsagePurpose, SanType,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{ClientConfig, RootCertStore, ServerConfig, ServerConnection, StreamOwned};

/// ALPN protocols for the legacy server configs and the legacy
/// client config ([`client_config`]), in preference order. Exactly
/// `http/1.1`: the legacy accept loop hands the TLS stream to the
/// HTTP/1.1 handler directly, and callers of [`client_config`] write
/// HTTP/1.1 onto the stream themselves, so neither may promise `h2`
/// (see module docs). The outbound provider client proper uses
/// [`ALPN_PROTOCOLS_H2`] via [`client_config_h2`].
pub const ALPN_PROTOCOLS: &[&[u8]] = &[b"http/1.1"];

/// ALPN protocols for the HTTP/2 server configs
/// ([`server_config_h2_with_mtls`] / [`server_config_from_pem_h2`])
/// and the outbound provider client ([`client_config_h2`]), in
/// preference order: `h2` first, `http/1.1` fallback. On the server
/// side only valid when the accepted connection is served by
/// [`serve_tls_connection`], which dispatches on the negotiated
/// protocol; on the client side the dispatch is inside
/// [`https_request_with_headers`] / [`open_https_stream`].
pub const ALPN_PROTOCOLS_H2: &[&[u8]] = &[b"h2", b"http/1.1"];
use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;
use unified_core::TlsConfig;

use crate::wave18::ProxyConfig;

/// The ring crypto provider, passed explicitly to every rustls builder
/// (no process-global default to install). Upstream deprecates ring for
/// lacking post-quantum groups; it is kept deliberately because it builds
/// without a C toolchain (aws-lc-rs), which matters for this single binary.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// mTLS settings for the HTTPS listener. Off by default
/// (`client_ca_path: None` = no client-certificate request at all, the
/// pre-wave-6 behaviour).
///
/// Coordinator wiring note (core/unified are outside this lane): add
/// `client_ca_path: Option<String>` + `require_client_cert: bool`
/// (serde-defaulted) to `unified_core::TlsConfig`, build an
/// [`MtlsConfig`] from them in the `unified` binary, call
/// [`server_config_with_mtls`] instead of [`server_config`], and log the
/// mTLS mode at startup. Until then mTLS is reachable through this API
/// (and proven live against it) but not yet from the config file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MtlsConfig {
    /// PEM file with the CA certificate(s) client certificates must
    /// chain to. `None` disables mTLS entirely.
    pub client_ca_path: Option<String>,
    /// With a client CA set: `true` rejects clients presenting no
    /// certificate; `false` lets anonymous clients through but still
    /// rejects a presented certificate that fails verification.
    /// `true` without `client_ca_path` is a configuration error
    /// (fail loud, never silently serve without the requested check).
    pub require_client_cert: bool,
}

impl MtlsConfig {
    pub fn is_enabled(&self) -> bool {
        self.client_ca_path.is_some()
    }
}

/// Parse PEM CA certificate(s) into a rustls root store.
fn root_store_from_pem(ca_pem: &str, label: &str) -> Result<RootCertStore, String> {
    use rustls::pki_types::pem::PemObject;
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(ca_pem.as_bytes())
            .collect::<Result<_, _>>()
            .map_err(|e| format!("{label} CA certificate PEM: {e}"))?;
    if certs.is_empty() {
        return Err(format!("{label} CA certificate PEM: no CERTIFICATE block found"));
    }
    let mut roots = RootCertStore::empty();
    for cert in certs {
        roots.add(cert).map_err(|e| format!("{label} CA certificate: {e}"))?;
    }
    Ok(roots)
}

/// Build a rustls server config directly from PEM cert chain + key,
/// with optional mTLS: `client_ca_pem` is the PEM of the CA client
/// certificates must chain to; `require_client_cert` rejects anonymous
/// clients when true, allows them (but not invalid certs) when false.
pub fn server_config_from_pem_with_mtls(
    cert_pem: &str,
    key_pem: &str,
    client_ca_pem: Option<&str>,
    require_client_cert: bool,
) -> Result<Arc<ServerConfig>, String> {
    server_config_from_pem_alpn(cert_pem, key_pem, client_ca_pem, require_client_cert, ALPN_PROTOCOLS)
}

/// [`server_config_from_pem_with_mtls`] advertising `h2, http/1.1`
/// ([`ALPN_PROTOCOLS_H2`]). Pair with [`serve_tls_connection`]; never
/// feed the accepted stream straight to an HTTP/1.1-only handler.
pub fn server_config_from_pem_h2_with_mtls(
    cert_pem: &str,
    key_pem: &str,
    client_ca_pem: Option<&str>,
    require_client_cert: bool,
) -> Result<Arc<ServerConfig>, String> {
    server_config_from_pem_alpn(cert_pem, key_pem, client_ca_pem, require_client_cert, ALPN_PROTOCOLS_H2)
}

fn server_config_from_pem_alpn(
    cert_pem: &str,
    key_pem: &str,
    client_ca_pem: Option<&str>,
    require_client_cert: bool,
    alpn: &[&[u8]],
) -> Result<Arc<ServerConfig>, String> {
    if require_client_cert && client_ca_pem.is_none() {
        return Err(
            "TLS mTLS: require_client_cert is set but no client CA is configured              (set tls.client_ca_path); refusing to serve without the requested check"
                .into(),
        );
    }
    let (certs, key) = load_pem_material(cert_pem, key_pem)?;
    let builder = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS server config: {e}"))?;
    let builder = match client_ca_pem {
        Some(ca_pem) => {
            let roots = root_store_from_pem(ca_pem, "TLS client")?;
            let mut verifier = WebPkiClientVerifier::builder_with_provider(
                Arc::new(roots),
                provider(),
            );
            if !require_client_cert {
                verifier = verifier.allow_unauthenticated();
            }
            let verifier = verifier
                .build()
                .map_err(|e| format!("TLS client certificate verifier: {e}"))?;
            builder.with_client_cert_verifier(verifier)
        }
        None => builder.with_no_client_auth(),
    };
    let mut config = builder
        .with_single_cert(certs, key)
        .map_err(|e| format!("TLS server config: {e}"))?;
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Ok(Arc::new(config))
}

/// Build a rustls server config directly from PEM cert chain + key
/// (no client authentication; see [`server_config_from_pem_with_mtls`]).
pub fn server_config_from_pem(cert_pem: &str, key_pem: &str) -> Result<Arc<ServerConfig>, String> {
    server_config_from_pem_with_mtls(cert_pem, key_pem, None, false)
}

/// [`server_config_from_pem`] advertising `h2, http/1.1`; pair with
/// [`serve_tls_connection`].
pub fn server_config_from_pem_h2(cert_pem: &str, key_pem: &str) -> Result<Arc<ServerConfig>, String> {
    server_config_from_pem_h2_with_mtls(cert_pem, key_pem, None, false)
}

/// The ALPN protocol negotiated on an accepted connection, if the
/// client offered ALPN (`Some("http/1.1")` on the legacy configs;
/// `"h2"` only on the h2 configs served by [`serve_tls_connection`],
/// which reports the negotiated protocol itself). For honest
/// startup/request logging and tests.
pub fn negotiated_alpn(stream: &StreamOwned<ServerConnection, TcpStream>) -> Option<String> {
    stream
        .conn
        .alpn_protocol()
        .map(|p| String::from_utf8_lossy(p).into_owned())
}

/// A generated local CA plus a leaf server certificate signed by it, all PEM.
/// Write `ca_cert_pem` where clients can trust it (`curl --cacert ca.pem`)
/// and serve `cert_pem`/`key_pem`; keep `ca_key_pem` private.
#[derive(Debug, Clone)]
pub struct CaBundle {
    pub ca_cert_pem: String,
    pub ca_key_pem: String,
    pub cert_pem: String,
    pub key_pem: String,
}

fn san_list(hosts: &[String]) -> Result<Vec<SanType>, String> {
    let mut sans = Vec::new();
    for host in hosts {
        let host = host.trim();
        if host.is_empty() {
            continue;
        }
        if let Ok(ip) = host.parse::<IpAddr>() {
            sans.push(SanType::IpAddress(ip));
        } else {
            let name = Ia5String::try_from(host.to_string())
                .map_err(|e| format!("invalid TLS host {host:?}: {e}"))?;
            sans.push(SanType::DnsName(name));
        }
    }
    if sans.is_empty() {
        return Err("TLS: at least one host is required for a generated certificate".into());
    }
    Ok(sans)
}

/// rcgen's default validity (1975..4096) is needlessly extreme; generated
/// local certificates get a sane window instead.
fn set_validity(params: &mut CertificateParams, days: i64) {
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(days);
}

fn leaf_params(hosts: &[String], cn: &str) -> Result<CertificateParams, String> {
    let mut params = CertificateParams::default();
    set_validity(&mut params, 825);
    params.subject_alt_names = san_list(hosts)?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, cn);
    params.distinguished_name = dn;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    Ok(params)
}

/// Generate an ephemeral self-signed server certificate (PEM cert + key)
/// covering `hosts`. A client that is handed this exact PEM can trust it
/// directly (`curl --cacert cert.pem`, or `tls.ca_cert_path`); otherwise
/// clients must skip verification (`curl -k`). For a reusable local CA use
/// [`generate_ca_and_leaf`] instead. Local development only.
pub fn generate_self_signed(hosts: &[String]) -> Result<(String, String), String> {
    let params = leaf_params(hosts, "unified local (self-signed)")?;
    let key = KeyPair::generate().map_err(|e| format!("TLS key generation: {e}"))?;
    let cert = params
        .self_signed(&key)
        .map_err(|e| format!("TLS self-signed certificate: {e}"))?;
    Ok((cert.pem(), key.serialize_pem()))
}

fn generate_local_ca() -> Result<(rcgen::Certificate, KeyPair), String> {
    let mut ca_params = CertificateParams::default();
    set_validity(&mut ca_params, 3650);
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "unified local CA");
    ca_params.distinguished_name = dn;
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let ca_key = KeyPair::generate().map_err(|e| format!("TLS CA key generation: {e}"))?;
    let ca_cert = ca_params
        .self_signed(&ca_key)
        .map_err(|e| format!("TLS CA certificate: {e}"))?;
    Ok((ca_cert, ca_key))
}

fn sign_server_leaf(
    hosts: &[String],
    ca_cert: &rcgen::Certificate,
    ca_key: &KeyPair,
) -> Result<(String, String), String> {
    let leaf_key = KeyPair::generate().map_err(|e| format!("TLS key generation: {e}"))?;
    let leaf = leaf_params(hosts, "unified local")?
        .signed_by(&leaf_key, ca_cert, ca_key)
        .map_err(|e| format!("TLS leaf certificate: {e}"))?;
    Ok((leaf.pem(), leaf_key.serialize_pem()))
}

fn sign_client_leaf(
    client_cn: &str,
    ca_cert: &rcgen::Certificate,
    ca_key: &KeyPair,
) -> Result<(String, String), String> {
    let cn = client_cn.trim();
    if cn.is_empty() {
        return Err("TLS client certificate: a non-empty client name is required".into());
    }
    let mut params = CertificateParams::default();
    set_validity(&mut params, 825);
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, cn);
    params.distinguished_name = dn;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
    let client_key =
        KeyPair::generate().map_err(|e| format!("TLS client key generation: {e}"))?;
    let client = params
        .signed_by(&client_key, ca_cert, ca_key)
        .map_err(|e| format!("TLS client certificate: {e}"))?;
    Ok((client.pem(), client_key.serialize_pem()))
}

/// Generate a local CA and a leaf server certificate for `hosts` signed by
/// it. This is the verified-local-HTTPS path: clients trust `ca.pem` once
/// and then verify the leaf normally, exactly like a public CA.
pub fn generate_ca_and_leaf(hosts: &[String]) -> Result<CaBundle, String> {
    let (ca_cert, ca_key) = generate_local_ca()?;
    let (cert_pem, key_pem) = sign_server_leaf(hosts, &ca_cert, &ca_key)?;
    Ok(CaBundle {
        ca_cert_pem: ca_cert.pem(),
        ca_key_pem: ca_key.serialize_pem(),
        cert_pem,
        key_pem,
    })
}

/// A local CA plus a server leaf and one client leaf signed by it, all
/// PEM: everything a local mTLS setup needs. Serve `cert_pem`/`key_pem`
/// with `ca_cert_pem` as the client CA
/// ([`server_config_from_pem_with_mtls`]); the client presents
/// `client_cert_pem`/`client_key_pem` and trusts `ca_cert_pem`
/// (`curl --cacert ca.pem --cert client.pem --key client-key.pem`).
/// Keep `ca_key_pem` and `client_key_pem` private.
#[derive(Debug, Clone)]
pub struct MtlsBundle {
    pub ca_cert_pem: String,
    pub ca_key_pem: String,
    pub cert_pem: String,
    pub key_pem: String,
    pub client_cert_pem: String,
    pub client_key_pem: String,
}

/// Generate a local CA, a server leaf for `hosts`, and a client leaf for
/// `client_cn`, all from the one CA. Local development / small private
/// deployments; for anything larger use a real CA and point
/// [`MtlsConfig::client_ca_path`] at it.
pub fn generate_mtls_bundle(hosts: &[String], client_cn: &str) -> Result<MtlsBundle, String> {
    let (ca_cert, ca_key) = generate_local_ca()?;
    let (cert_pem, key_pem) = sign_server_leaf(hosts, &ca_cert, &ca_key)?;
    let (client_cert_pem, client_key_pem) = sign_client_leaf(client_cn, &ca_cert, &ca_key)?;
    Ok(MtlsBundle {
        ca_cert_pem: ca_cert.pem(),
        ca_key_pem: ca_key.serialize_pem(),
        cert_pem,
        key_pem,
        client_cert_pem,
        client_key_pem,
    })
}

/// Parse a PEM certificate chain + private key into rustls material.
pub fn load_pem_material(
    cert_pem: &str,
    key_pem: &str,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), String> {
    use rustls::pki_types::pem::PemObject;
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(cert_pem.as_bytes())
            .collect::<Result<_, _>>()
            .map_err(|e| format!("TLS certificate PEM: {e}"))?;
    if certs.is_empty() {
        return Err("TLS certificate PEM: no CERTIFICATE block found".into());
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|e| format!("TLS private key PEM: {e}"))?;
    Ok((certs, key))
}

/// What the HTTPS listener is serving, for honest startup logging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TlsSource {
    /// Real certificate/key files from the config.
    Files { cert_path: String, key_path: String },
    /// Ephemeral self-signed certificate generated at startup.
    SelfSigned { hosts: Vec<String> },
}

/// Build the rustls server config from `tls` settings. Fails loudly (never
/// silently falls back to plain HTTP) when files are missing/unreadable,
/// only one of cert/key is set, or TLS is enabled with neither a cert pair
/// nor `self_signed`.
pub fn server_config(tls: &TlsConfig) -> Result<(Arc<ServerConfig>, TlsSource), String> {
    server_config_with_mtls(tls, &MtlsConfig::default())
}

/// [`server_config`] plus mTLS from `mtls` (off when
/// `mtls.client_ca_path` is `None`). The client CA file is read at
/// startup and any failure — missing file, no CERTIFICATE block, or
/// `require_client_cert` without a CA — fails loudly; the listener
/// never silently downgrades to no-client-auth.
pub fn server_config_with_mtls(
    tls: &TlsConfig,
    mtls: &MtlsConfig,
) -> Result<(Arc<ServerConfig>, TlsSource), String> {
    server_config_alpn(tls, mtls, ALPN_PROTOCOLS)
}

/// [`server_config_with_mtls`] advertising `h2, http/1.1`
/// ([`ALPN_PROTOCOLS_H2`]). This is the config the gateway server
/// should build once its accept loop calls [`serve_tls_connection`]
/// (see module docs for the exact wiring).
pub fn server_config_h2_with_mtls(
    tls: &TlsConfig,
    mtls: &MtlsConfig,
) -> Result<(Arc<ServerConfig>, TlsSource), String> {
    server_config_alpn(tls, mtls, ALPN_PROTOCOLS_H2)
}

fn server_config_alpn(
    tls: &TlsConfig,
    mtls: &MtlsConfig,
    alpn: &[&[u8]],
) -> Result<(Arc<ServerConfig>, TlsSource), String> {
    let (cert_pem, key_pem, source) = match (&tls.cert_path, &tls.key_path) {
        (Some(cert_path), Some(key_path)) => {
            let cert_pem = std::fs::read_to_string(cert_path)
                .map_err(|e| format!("TLS cert_path {cert_path}: {e}"))?;
            let key_pem = std::fs::read_to_string(key_path)
                .map_err(|e| format!("TLS key_path {key_path}: {e}"))?;
            (cert_pem, key_pem, TlsSource::Files {
                cert_path: cert_path.clone(),
                key_path: key_path.clone(),
            })
        }
        (None, None) if tls.self_signed => {
            let (cert_pem, key_pem) = generate_self_signed(&tls.hosts)?;
            (cert_pem, key_pem, TlsSource::SelfSigned { hosts: tls.hosts.clone() })
        }
        (None, None) => {
            return Err(
                "TLS enabled but no certificate configured: set tls.cert_path + tls.key_path, \
                 or tls.self_signed=true for a local self-signed certificate"
                    .into(),
            );
        }
        _ => {
            return Err(
                "TLS cert_path and key_path must be set together (or neither, for self_signed)"
                    .into(),
            );
        }
    };
    let client_ca_pem = match &mtls.client_ca_path {
        Some(path) => Some(
            std::fs::read_to_string(path)
                .map_err(|e| format!("TLS client_ca_path {path}: {e}"))?,
        ),
        None => None,
    };
    Ok((
        server_config_from_pem_alpn(
            &cert_pem,
            &key_pem,
            client_ca_pem.as_deref(),
            mtls.require_client_cert,
            alpn,
        )?,
        source,
    ))
}

/// Wrap an accepted TCP stream in TLS. The handshake completes lazily on
/// first read/write through the returned stream.
pub fn accept_tls(
    stream: TcpStream,
    config: Arc<ServerConfig>,
) -> Result<StreamOwned<ServerConnection, TcpStream>, String> {
    let conn = ServerConnection::new(config).map_err(|e| format!("TLS accept: {e}"))?;
    Ok(StreamOwned::new(conn, stream))
}

/// Build a verifying rustls client config: public web roots plus, when
/// given, extra PEM CA certificate(s) for a private/self-signed upstream.
/// Advertises ALPN `http/1.1` only — for callers that write HTTP/1.1
/// onto the TLS stream themselves. The gateway's own provider client
/// uses [`client_config_h2`] and dispatches on the negotiated protocol.
pub fn client_config(extra_ca_pem: Option<&str>) -> Result<Arc<ClientConfig>, String> {
    client_config_with_client_auth(extra_ca_pem, None)
}

/// [`client_config`] advertising ALPN `h2, http/1.1`
/// ([`ALPN_PROTOCOLS_H2`]): the outbound provider client config. Only
/// pair it with a transport that dispatches on the negotiated
/// protocol ([`https_request_with_headers`], [`open_https_stream`]);
/// writing HTTP/1.1 onto a connection that negotiated `h2` corrupts it.
pub fn client_config_h2(extra_ca_pem: Option<&str>) -> Result<Arc<ClientConfig>, String> {
    client_config_alpn(extra_ca_pem, None, ALPN_PROTOCOLS_H2)
}

/// [`client_config`] plus an optional client certificate (PEM cert
/// chain + key) to present when the upstream asks for one — the client
/// half of mTLS, e.g. for a provider behind a private gateway that
/// requires client certificates.
pub fn client_config_with_client_auth(
    extra_ca_pem: Option<&str>,
    client_cert: Option<(&str, &str)>,
) -> Result<Arc<ClientConfig>, String> {
    client_config_alpn(extra_ca_pem, client_cert, ALPN_PROTOCOLS)
}

/// [`client_config_h2`] plus an optional client certificate (mTLS
/// upstream that also speaks HTTP/2).
pub fn client_config_h2_with_client_auth(
    extra_ca_pem: Option<&str>,
    client_cert: Option<(&str, &str)>,
) -> Result<Arc<ClientConfig>, String> {
    client_config_alpn(extra_ca_pem, client_cert, ALPN_PROTOCOLS_H2)
}

fn client_config_alpn(
    extra_ca_pem: Option<&str>,
    client_cert: Option<(&str, &str)>,
    alpn: &[&[u8]],
) -> Result<Arc<ClientConfig>, String> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(pem) = extra_ca_pem {
        let extra = root_store_from_pem(pem, "TLS")?;
        roots.roots.extend(extra.roots);
    }
    let builder = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS client config: {e}"))?
        .with_root_certificates(roots);
    let mut config = match client_cert {
        Some((cert_pem, key_pem)) => {
            let (certs, key) = load_pem_material(cert_pem, key_pem)?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|e| format!("TLS client certificate: {e}"))?
        }
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Ok(Arc::new(config))
}

/// One complete upstream HTTP response: status, headers (original case,
/// order preserved, duplicates kept) and body. The gateway needs the
/// headers — `Retry-After` for backoff/credential cooldown and
/// `Content-Type` to detect an SSE-only provider — so the transport
/// returns them instead of discarding everything but the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// Lossy text form (JSON/SSE callers).
    pub body: String,
    /// Exact response bytes (wave 18 media passthrough: audio /
    /// image payloads must not pass through lossy UTF-8).
    pub body_bytes: Vec<u8>,
}

impl HttpResponse {
    pub fn new(status: u16, headers: Vec<(String, String)>, body: String) -> Self {
        let body_bytes = body.as_bytes().to_vec();
        Self { status, headers, body, body_bytes }
    }
}

/// Upper bound honoured for an upstream `Retry-After` (7 days). A larger
/// or absurd value is clamped, never trusted into an overflow.
pub const MAX_RETRY_AFTER_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Error text for an outbound request aborted through
/// [`RequestCancel`]. Callers that cancelled deliberately (a hedge
/// loser) recognise their own cancellation by the token, not by
/// matching this string; it exists so logs/monitor details say
/// exactly what happened instead of a bare socket error.
pub const REQUEST_CANCELLED: &str = "request cancelled by caller (hedge loser)";

/// Cooperative + forceful cancellation for one outbound buffered
/// request (wave 14, gateway hedging). The transport registers a
/// clone of the connected socket here; [`RequestCancel::cancel`]
/// sets the flag and shuts that socket down, so a loser blocked
/// reading a slow upstream aborts promptly instead of running to
/// the upstream timeout. Cancellation before the request is fully
/// written prevents the write (checked after connect/handshake);
/// cancellation after the write cannot unsend it — the upstream
/// may still process and bill it — which is why
/// [`RequestCancel::request_fully_sent`] is tracked separately for
/// honest monitor accounting. DNS resolution itself is not
/// interruptible; the connect phase polls the flag in short
/// slices. Cheap to clone; all clones share one state.
#[derive(Debug, Clone, Default)]
pub struct RequestCancel {
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    fully_sent: Arc<std::sync::atomic::AtomicBool>,
    socket: Arc<std::sync::Mutex<Option<TcpStream>>>,
}

impl RequestCancel {
    pub fn new() -> Self {
        Self::default()
    }
    /// Abort the request: flag it and shut down the registered
    /// socket (if the transport has connected yet). Idempotent.
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Ok(slot) = self.socket.lock() {
            if let Some(sock) = slot.as_ref() {
                let _ = sock.shutdown(std::net::Shutdown::Both);
            }
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::SeqCst)
    }
    /// True once the full request was written to the upstream.
    /// A cancelled attempt with this set may still be processed
    /// (and billed) upstream; with it clear, nothing was submitted.
    pub fn request_fully_sent(&self) -> bool {
        self.fully_sent.load(std::sync::atomic::Ordering::SeqCst)
    }
    pub(crate) fn register_socket(&self, sock: &TcpStream) {
        if let Ok(clone) = sock.try_clone() {
            if let Ok(mut slot) = self.socket.lock() {
                *slot = Some(clone);
            }
        }
        // Cancel may have raced ahead of registration.
        if self.is_cancelled() {
            self.cancel();
        }
    }
    pub(crate) fn mark_fully_sent(&self) {
        self.fully_sent
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err(REQUEST_CANCELLED.to_string())
        } else {
            Ok(())
        }
    }
}

impl HttpResponse {
    /// First header with this name (case-insensitive), if present.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn content_type(&self) -> Option<&str> {
        self.header("content-type")
    }

    /// `Content-Type: text/event-stream` (parameters allowed): the
    /// upstream answered with an SSE stream, not a JSON document.
    pub fn is_sse(&self) -> bool {
        self.content_type()
            .map(|ct| {
                ct.split(';').next().unwrap_or("").trim()
                    .eq_ignore_ascii_case("text/event-stream")
            })
            .unwrap_or(false)
    }

    /// Upstream-requested backoff in milliseconds, from `Retry-After`
    /// (delta-seconds, fractional seconds, or an HTTP-date) or the
    /// `retry-after-ms` variant some providers send. `None` when the
    /// upstream sent neither (or an unparseable/negative value).
    pub fn retry_after_ms(&self) -> Option<u64> {
        if let Some(v) = self.header("retry-after") {
            if let Some(ms) = parse_retry_after_ms(v, now_unix_secs()) {
                return Some(ms);
            }
        }
        self.header("retry-after-ms")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|ms| ms.min(MAX_RETRY_AFTER_MS))
    }

    /// [`Self::retry_after_ms`] rounded up to whole seconds (the
    /// `Retry-After` header / `GatewayError` granularity).
    pub fn retry_after_secs(&self) -> Option<u64> {
        self.retry_after_ms().map(|ms| ms.div_ceil(1000))
    }
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parse a `Retry-After` value at `now_unix` (seconds): delta-seconds
/// (`"37"`, `"1.5"`), or an IMF-fixdate HTTP-date
/// (`"Wed, 21 Oct 2015 07:28:00 GMT"`). Past dates mean retry now
/// (`Some(0)`); garbage/negative values are `None`.
pub fn parse_retry_after_ms(value: &str, now_unix: i64) -> Option<u64> {
    let value = value.trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(secs.saturating_mul(1000).min(MAX_RETRY_AFTER_MS));
    }
    if let Ok(secs) = value.parse::<f64>() {
        if secs.is_finite() && secs >= 0.0 {
            return Some(((secs * 1000.0).ceil() as u64).min(MAX_RETRY_AFTER_MS));
        }
        return None;
    }
    let target = http_date_to_unix(value)?;
    let delta_ms = (target.saturating_sub(now_unix)).saturating_mul(1000);
    Some(delta_ms.clamp(0, MAX_RETRY_AFTER_MS as i64) as u64)
}

/// IMF-fixdate (`Wed, 21 Oct 2015 07:28:00 GMT`) to Unix seconds.
fn http_date_to_unix(value: &str) -> Option<i64> {
    let rest = value.split_once(',').map(|(_, r)| r.trim()).unwrap_or(value);
    let mut parts = rest.split_whitespace();
    let day: i64 = parts.next()?.parse().ok()?;
    let month = match parts.next()? {
        "Jan" => 1, "Feb" => 2, "Mar" => 3, "Apr" => 4,
        "May" => 5, "Jun" => 6, "Jul" => 7, "Aug" => 8,
        "Sep" => 9, "Oct" => 10, "Nov" => 11, "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let mut hms = parts.next()?.split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let min: i64 = hms.next()?.parse().ok()?;
    let sec: i64 = hms.next()?.parse().ok()?;
    if !(1..=31).contains(&day) || !(0..24).contains(&hour)
        || !(0..60).contains(&min) || !(0..61).contains(&sec)
    {
        return None;
    }
    // Days from civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3600 + min * 60 + sec)
}

/// Split an http(s) URL into (host, port, path). Host may be a DNS name,
/// an IPv4 address, or a bracketed IPv6 address.
fn parse_url(url: &str, scheme: &str, default_port: u16) -> Result<(String, u16, String), String> {
    // Error messages never echo the URL: it may carry a secret in
    // userinfo or the query string, and errors reach logs/monitors.
    if url.chars().any(|c| c.is_control() || c == ' ' || c == '\\') {
        return Err("invalid URL: control or space character".into());
    }
    // Fragments are client-side only and must not be sent upstream.
    let url = url.split('#').next().unwrap_or(url);
    let rest = url
        .get(..scheme.len())
        .filter(|s| s.eq_ignore_ascii_case(scheme))
        .map(|_| &url[scheme.len()..])
        .ok_or_else(|| format!("unsupported URL scheme (expected {scheme})"))?;
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let path = match &rest[authority_end..] {
        "" => "/".to_string(),
        s if s.starts_with('?') => format!("/{s}"),
        s => s.to_string(),
    };
    if authority.contains('@') {
        return Err("URL userinfo is not supported".into());
    }
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let end = stripped.find(']').ok_or("invalid IPv6 host in URL")?;
        let host = &stripped[..end];
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return Err("invalid IPv6 host in URL".into());
        }
        let port = match &stripped[end + 1..] {
            "" => default_port,
            s => s
                .strip_prefix(':')
                .and_then(|p| p.parse().ok())
                .ok_or("invalid port in URL")?,
        };
        (host.to_string(), port)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) => {
                (h.to_string(), p.parse().map_err(|_| "invalid port in URL")?)
            }
            Some(_) if authority.contains(':') => {
                return Err("invalid port in URL".into());
            }
            _ => (authority.to_string(), default_port),
        }
    };
    if host.is_empty() {
        return Err("missing host in URL".into());
    }
    if port == 0 {
        return Err("invalid port in URL: 0".into());
    }
    if !host.contains(':')
        && !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'))
    {
        return Err("invalid host in URL".into());
    }
    Ok((host, port, path))
}

/// Split an https URL into (host, port, path).
pub fn parse_https_url(url: &str) -> Result<(String, u16, String), String> {
    parse_url(url, "https://", 443)
}

/// Split an http URL into (host, port, path).
pub fn parse_http_url(url: &str) -> Result<(String, u16, String), String> {
    parse_url(url, "http://", 80)
}

fn build_request(
    method: &str,
    path: &str,
    host: &str,
    port: u16,
    default_port: u16,
    headers: &[(String, String)],
    body: &str,
) -> String {
    String::from_utf8_lossy(&build_request_bytes(
        method, path, host, port, default_port, headers, body.as_bytes()))
        .into_owned()
}

fn build_request_bytes(
    method: &str,
    path: &str,
    host: &str,
    port: u16,
    default_port: u16,
    headers: &[(String, String)],
    body: &[u8],
) -> Vec<u8> {
    let host_header = if host.contains(':') {
        format!("[{host}]:{port}")
    } else if port == default_port {
        host.to_string()
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        // Defense in depth: a header name/value carrying CRLF would
        // split the request; render controls as spaces, never raw.
        let clean = |s: &str| -> String {
            s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
        };
        req.push_str(&format!("{}: {}\r\n", clean(k), clean(v)));
    }
    req.push_str("\r\n");
    let mut out = req.into_bytes();
    out.extend_from_slice(body);
    out
}

/// True once `raw` holds a complete response head plus the full body
/// its headers promise (Content-Length met, terminal chunk seen, or a
/// bodyless status), so the reader need not wait for close/timeout.
/// Responses with neither length nor chunking (e.g. an SSE stream) are
/// complete only at EOF.
fn response_complete(raw: &[u8]) -> bool {
    // Byte-accurate: a binary body must not be measured through
    // lossy UTF-8 (replacement chars inflate the length and would
    // truncate media payloads early).
    let Some(split) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..split]);
    let status: u16 = head.split_whitespace().nth(1)
        .and_then(|s| s.parse().ok()).unwrap_or(0);
    if matches!(status, 204 | 304) {
        return true;
    }
    let body = &raw[split + 4..];
    let lower = head.to_ascii_lowercase();
    if lower.contains("transfer-encoding: chunked") {
        return chunked_body_complete_bytes(body);
    }
    for line in lower.lines() {
        if let Some(v) = line.strip_prefix("content-length:") {
            if let Ok(want) = v.trim().parse::<usize>() {
                return body.len() >= want;
            }
        }
    }
    false
}

fn chunked_body_complete_bytes(body: &[u8]) -> bool {
    let mut rest = body;
    loop {
        let Some(nl) = rest.windows(2).position(|w| w == b"\r\n") else {
            return false;
        };
        let size_str = String::from_utf8_lossy(&rest[..nl]);
        let size_str = size_str.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_str, 16) else {
            return false;
        };
        if size == 0 {
            return true;
        }
        let start = nl + 2;
        if rest.len() < start + size + 2 {
            return false;
        }
        rest = &rest[start + size + 2..];
    }
}


/// Read a full response from `reader`. `tolerate_read_error` (TLS) keeps
/// a complete-looking response when the peer closes without
/// close_notify; plain HTTP surfaces a mid-body error instead of
/// silently truncating.
fn read_http_response<R: Read>(
    reader: &mut R,
    label: &str,
    tolerate_read_error: bool,
) -> Result<HttpResponse, String> {
    let mut raw = Vec::new();
    let mut tmp = [0u8; 8192];
    loop {
        if response_complete(&raw) {
            break;
        }
        if raw.len() > MAX_OUTBOUND_RESPONSE_BODY + MAX_TRANSPORT_HEAD {
            return Err(format!(
                "upstream response from {label} exceeds {} bytes",
                MAX_OUTBOUND_RESPONSE_BODY
            ));
        }
        match reader.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&tmp[..n]),
            Err(e) if !raw.is_empty() && tolerate_read_error => {
                let _ = e;
                break;
            }
            Err(e) => return Err(format!("read from {label}: {e}")),
        }
    }
    parse_http_response_bytes(&raw)
}

/// HTTPS provider client (rustls, verified), returning status,
/// headers and body. Offers ALPN `h2, http/1.1` and speaks whichever
/// the provider negotiates (wave 10; see module docs for the one
/// safe HTTP/1.1 retry). `extra_ca_pem` adds a private CA on top of
/// the public roots; there is deliberately no "skip verification"
/// mode. Use [`https_request_negotiated`] to learn which protocol
/// carried the call.
pub fn https_request_with_headers(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
) -> Result<HttpResponse, String> {
    https_request_negotiated_inner(method, url, headers, body, timeout, extra_ca_pem, None, None, None)
        .map(|(resp, _protocol)| resp)
}

/// [`https_request_with_headers`] presenting a client certificate
/// (PEM cert chain + key) — for upstreams that require mTLS.
#[allow(clippy::too_many_arguments)]
pub fn https_request_with_client_auth(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    client_cert: Option<(&str, &str)>,
) -> Result<HttpResponse, String> {
    https_request_negotiated_inner(method, url, headers, body, timeout, extra_ca_pem, client_cert, None, None)
        .map(|(resp, _protocol)| resp)
}

/// [`https_request_with_headers`] also reporting the negotiated
/// protocol (`h2` when the provider offered it over ALPN, otherwise
/// `http/1.1`).
pub fn https_request_negotiated(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
) -> Result<(HttpResponse, NegotiatedProtocol), String> {
    https_request_negotiated_inner(method, url, headers, body, timeout, extra_ca_pem, None, None, None)
}

/// [`https_request_negotiated`] with a [`RequestCancel`]: cancelling
/// shuts the socket down (aborting connect/handshake/read promptly)
/// and suppresses the safe HTTP/1.1 retry — a cancelled attempt is
/// never resubmitted.
#[allow(clippy::too_many_arguments)]
pub fn https_request_negotiated_cancellable(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    cancel: &RequestCancel,
) -> Result<(HttpResponse, NegotiatedProtocol), String> {
    https_request_negotiated_inner(
        method, url, headers, body, timeout, extra_ca_pem, None, Some(cancel), None)
    .map_err(|e| {
        if cancel.is_cancelled() {
            REQUEST_CANCELLED.to_string()
        } else {
            e
        }
    })
}

/// Largest buffered outbound response body accepted (64 MiB). The
/// buffered provider path previously read without bound, so a broken
/// or hostile upstream could OOM the gateway; chat/embedding replies
/// are orders of magnitude below this. Streaming bodies are not
/// capped here (the pump bounds what it forwards/keeps).
pub const MAX_OUTBOUND_RESPONSE_BODY: usize = 64 * 1024 * 1024;

/// Why an outbound attempt failed, for the one safe retry: a failure
/// *before* the request was submitted (TLS/HTTP-2 handshake, or an
/// HTTP/2 `REFUSED_STREAM`, which by RFC 9113 means the request was
/// not processed) may be retried once offering only HTTP/1.1. Any
/// other failure is final — retrying could duplicate a POST the
/// provider already acted on.
enum OutboundFailure {
    PreRequest(String),
    Fatal(String),
}

impl OutboundFailure {
    fn into_message(self) -> String {
        match self {
            Self::PreRequest(m) | Self::Fatal(m) => m,
        }
    }
}

/// Connect polling `cancel` in short slices during the
/// connect phase, so a hedge loser stuck connecting aborts within
/// ~50 ms instead of the full timeout. A slice timeout retries the
/// same address (a fresh socket each time; only the successful one
/// is kept); a refusal moves to the next address at once, exactly
/// as a plain connect. DNS resolution is not interruptible.

/// Wave 19 DNS pinning: validated addresses registered by the
/// gateway's egress check for `host:port`, dialed verbatim by
/// [`connect_std_cancellable`] instead of resolving again (which
/// could rebind to a denied address between check and connect).
/// Entries expire; TLS SNI / Host still name the original host.
static DNS_PINS: std::sync::Mutex<
    Option<std::collections::HashMap<(String, u16), (Vec<std::net::SocketAddr>, std::time::Instant)>>,
> = std::sync::Mutex::new(None);

pub fn register_dns_pins(host: &str, port: u16, addrs: Vec<std::net::SocketAddr>, ttl: Duration) {
    if addrs.is_empty() {
        return;
    }
    let mut guard = DNS_PINS.lock().unwrap();
    let map = guard.get_or_insert_with(std::collections::HashMap::new);
    map.retain(|_, (_, expiry)| *expiry > std::time::Instant::now());
    if map.len() > 512 {
        map.clear();
    }
    map.insert(
        (host.trim().trim_matches(['[', ']']).to_ascii_lowercase(), port),
        (addrs, std::time::Instant::now() + ttl),
    );
}

fn pinned_addrs(host: &str, port: u16) -> Option<Vec<std::net::SocketAddr>> {
    let mut guard = DNS_PINS.lock().unwrap();
    let map = guard.as_mut()?;
    let key = (host.trim().trim_matches(['[', ']']).to_ascii_lowercase(), port);
    match map.get(&key) {
        Some((addrs, expiry)) if *expiry > std::time::Instant::now() => Some(addrs.clone()),
        Some(_) => {
            map.remove(&key);
            None
        }
        None => None,
    }
}

fn connect_std_cancellable(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: Option<&RequestCancel>,
) -> Result<TcpStream, String> {
    use std::net::ToSocketAddrs as _;
    let addrs: Vec<std::net::SocketAddr> = match pinned_addrs(host, port) {
        Some(pinned) => pinned,
        None => (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("resolve {host}:{port}: {e}"))?
            .collect(),
    };
    if addrs.is_empty() {
        return Err(format!("resolve {host}:{port}: no addresses"));
    }
    // One overall connect budget across all resolved addresses, not
    // one timeout per address.
    let deadline = std::time::Instant::now() + timeout;
    let mut last_err = String::new();
    for addr in &addrs {
        loop {
            if let Some(cancel) = cancel {
                cancel.check()?;
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let slice = if cancel.is_some() {
                remaining.min(Duration::from_millis(50))
            } else {
                remaining
            };
            match TcpStream::connect_timeout(addr, slice) {
                Ok(sock) => {
                    let _ = sock.set_nodelay(true);
                    if let Some(cancel) = cancel {
                        cancel.register_socket(&sock);
                        cancel.check()?;
                    }
                    return Ok(sock);
                }
                Err(e) => {
                    last_err = format!("connect {host}:{port}: {e}");
                    // Only a slice timeout is retried on the same
                    // address; refusal/unreachable moves on.
                    let timed_out = matches!(
                        e.kind(),
                        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                    );
                    if cancel.is_none() || !timed_out {
                        break;
                    }
                }
            }
        }
    }
    if last_err.is_empty() {
        last_err = format!(
            "connect {host}:{port}: timed out after {}ms",
            timeout.as_millis()
        );
    }
    Err(last_err)
}


/// Wave 18: open a TCP tunnel to `host:port` through `proxy`
/// (HTTP CONNECT or SOCKS5). The returned socket speaks the origin
/// protocol directly; TLS (when the target is https) is layered on
/// top by the caller, so certificate verification still names the
/// origin host, never the proxy. Proxy credentials travel only in
/// the CONNECT/SOCKS handshake, never in errors.
pub fn proxy_connect(
    proxy: &ProxyConfig,
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: Option<&RequestCancel>,
) -> Result<TcpStream, String> {
    let mut sock = connect_std_cancellable(&proxy.host, proxy.port, timeout, cancel)
        .map_err(|e| format!("proxy {} connect failed: {e}", proxy.redacted()))?;
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));
    if let Some(cancel) = cancel {
        cancel.register_socket(&sock);
        cancel.check()?;
    }
    let result = if proxy.is_socks() {
        socks5_handshake(&mut sock, proxy, host, port)
    } else {
        http_connect_handshake(&mut sock, proxy, host, port)
    };
    result.map_err(|e| {
        if cancel.is_some_and(|c| c.is_cancelled()) {
            REQUEST_CANCELLED.to_string()
        } else {
            format!("proxy {} tunnel to {host}:{port} failed: {e}", proxy.redacted())
        }
    })?;
    if let Some(cancel) = cancel {
        cancel.check()?;
    }
    Ok(sock)
}

fn http_connect_handshake(
    sock: &mut TcpStream,
    proxy: &ProxyConfig,
    host: &str,
    port: u16,
) -> Result<(), String> {
    let authority = authority(host, port, 0);
    let mut req = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: close\r\n"
    );
    if let Some(auth) = proxy.basic_auth() {
        req.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
    }
    req.push_str("\r\n");
    sock.write_all(req.as_bytes()).map_err(|e| format!("CONNECT write: {e}"))?;
    let _ = sock.flush();
    // Read the response head byte-wise so no tunnel bytes are eaten.
    let mut head: Vec<u8> = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if head.len() > MAX_TRANSPORT_HEAD {
            return Err("CONNECT response head too large".into());
        }
        match sock.read(&mut byte) {
            Ok(0) => return Err("proxy closed during CONNECT".into()),
            Ok(_) => {
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") || head.ends_with(b"\n\n") {
                    break;
                }
            }
            Err(e) => return Err(format!("CONNECT read: {e}")),
        }
    }
    let text = String::from_utf8_lossy(&head);
    let status: u16 = text
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "malformed CONNECT response".to_string())?;
    if status != 200 {
        return Err(format!("proxy CONNECT refused with HTTP {status}"));
    }
    Ok(())
}

fn socks5_handshake(
    sock: &mut TcpStream,
    proxy: &ProxyConfig,
    host: &str,
    port: u16,
) -> Result<(), String> {
    let has_auth = proxy.username.is_some();
    let greeting: &[u8] = if has_auth { &[5, 2, 0, 2] } else { &[5, 1, 0] };
    sock.write_all(greeting).map_err(|e| format!("SOCKS5 greeting: {e}"))?;
    let mut reply = [0u8; 2];
    sock.read_exact(&mut reply).map_err(|e| format!("SOCKS5 greeting reply: {e}"))?;
    if reply[0] != 5 {
        return Err("SOCKS5 proxy answered with a bad version".into());
    }
    match reply[1] {
        0 => {}
        2 => {
            let user = proxy.username.as_deref().unwrap_or("");
            let pass = proxy.password.as_deref().unwrap_or("");
            if user.len() > 255 || pass.len() > 255 {
                return Err("SOCKS5 credentials too long".into());
            }
            let mut auth = vec![1u8, user.len() as u8];
            auth.extend_from_slice(user.as_bytes());
            auth.push(pass.len() as u8);
            auth.extend_from_slice(pass.as_bytes());
            sock.write_all(&auth).map_err(|e| format!("SOCKS5 auth: {e}"))?;
            let mut auth_reply = [0u8; 2];
            sock.read_exact(&mut auth_reply)
                .map_err(|e| format!("SOCKS5 auth reply: {e}"))?;
            if auth_reply[1] != 0 {
                return Err("SOCKS5 proxy rejected the credentials".into());
            }
        }
        0xff => return Err("SOCKS5 proxy accepted no auth method".into()),
        other => return Err(format!("SOCKS5 proxy chose unknown auth method {other}")),
    }
    // CONNECT with domain name (proxy resolves: socks5h semantics
    // for both spellings, so no local DNS leak for proxied hosts),
    // or an IP literal when the target already is one.
    let mut req = vec![5u8, 1, 0];
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            req.push(1);
            req.extend_from_slice(&v4.octets());
        }
        Ok(IpAddr::V6(v6)) => {
            req.push(4);
            req.extend_from_slice(&v6.octets());
        }
        Err(_) => {
            if host.len() > 255 {
                return Err("SOCKS5 target host too long".into());
            }
            req.push(3);
            req.push(host.len() as u8);
            req.extend_from_slice(host.as_bytes());
        }
    }
    req.extend_from_slice(&port.to_be_bytes());
    sock.write_all(&req).map_err(|e| format!("SOCKS5 connect: {e}"))?;
    let mut head = [0u8; 4];
    sock.read_exact(&mut head).map_err(|e| format!("SOCKS5 connect reply: {e}"))?;
    if head[0] != 5 {
        return Err("SOCKS5 proxy answered with a bad version".into());
    }
    if head[1] != 0 {
        return Err(format!("SOCKS5 connect refused with code {}", head[1]));
    }
    // Skip the bound address + port.
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut len = [0u8; 1];
            sock.read_exact(&mut len).map_err(|e| format!("SOCKS5 bound address: {e}"))?;
            len[0] as usize
        }
        other => return Err(format!("SOCKS5 proxy sent unknown address type {other}")),
    };
    let mut rest = vec![0u8; skip + 2];
    sock.read_exact(&mut rest).map_err(|e| format!("SOCKS5 bound address: {e}"))?;
    Ok(())
}


/// Connect to an HTTP proxy itself (absolute-URI form follows on
/// this socket; no tunnel handshake).
pub fn proxy_connect_http_form(
    proxy: &ProxyConfig,
    timeout: Duration,
    cancel: Option<&RequestCancel>,
) -> Result<TcpStream, String> {
    let sock = connect_std_cancellable(&proxy.host, proxy.port, timeout, cancel)
        .map_err(|e| format!("proxy {} connect failed: {e}", proxy.redacted()))?;
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));
    if let Some(cancel) = cancel {
        cancel.register_socket(&sock);
        cancel.check()?;
    }
    Ok(sock)
}

/// Connect to the origin, directly or through a proxy tunnel.
fn connect_target(
    host: &str,
    port: u16,
    timeout: Duration,
    cancel: Option<&RequestCancel>,
    proxy: Option<&ProxyConfig>,
) -> Result<TcpStream, String> {
    match proxy {
        Some(proxy) => proxy_connect(proxy, host, port, timeout, cancel),
        None => connect_std_cancellable(host, port, timeout, cancel),
    }
}

/// Connect + TLS handshake (verified). Returns the async TLS stream,
/// the negotiated ALPN protocol, and a clone of the raw socket (for
/// cancel-by-shutdown on the streaming path).
#[allow(clippy::type_complexity)]
async fn tls_connect_cancellable(
    host: &str,
    port: u16,
    config: Arc<ClientConfig>,
    timeout: Duration,
    cancel: Option<&RequestCancel>,
    proxy: Option<&ProxyConfig>,
) -> Result<(
    tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    Option<Vec<u8>>,
    TcpStream,
), String> {
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|e| format!("TLS server name {host:?}: {e}"))?;
    let sock = connect_target(host, port, timeout, cancel, proxy)?;
    let shutdown = sock
        .try_clone()
        .map_err(|e| format!("connect {host}:{port}: {e}"))?;
    if let Some(cancel) = cancel {
        cancel.register_socket(&shutdown);
        cancel.check()?;
    }
    sock.set_nonblocking(true)
        .map_err(|e| format!("connect {host}:{port}: {e}"))?;
    let tcp = tokio::net::TcpStream::from_std(sock)
        .map_err(|e| format!("connect {host}:{port}: {e}"))?;
    let connector = tokio_rustls::TlsConnector::from(config);
    let tls = tokio::time::timeout(timeout, connector.connect(server_name, tcp))
        .await
        .map_err(|_| {
            format!(
                "TLS handshake with {host}:{port}: timed out after {}ms",
                timeout.as_millis()
            )
        })?
        .map_err(|e| format!("TLS handshake with {host}:{port}: {e}"))?;
    let alpn = tls.get_ref().1.alpn_protocol().map(|p| p.to_vec());
    Ok((tls, alpn, shutdown))
}

fn authority(host: &str, port: u16, default_port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else if port == default_port {
        host.to_string()
    } else {
        format!("{host}:{port}")
    }
}

/// Build the HTTP/2 request head. Connection-specific headers are
/// dropped (HTTP/2 forbids them; `host`/`content-length` are
/// re-derived). An invalid header name/value is an error naming the
/// header only — never its value, which may be a credential — rather
/// than silently dropping e.g. `Authorization`.
fn h2_request_head(
    method: &str,
    host: &str,
    port: u16,
    path: &str,
    headers: &[(String, String)],
    body_len: usize,
) -> Result<http::Request<()>, String> {
    let uri = format!("https://{}{}", authority(host, port, 443), path);
    let mut builder = http::Request::builder().method(method).uri(&uri);
    for (name, value) in headers {
        if is_hop_by_hop(name) {
            continue;
        }
        let name_parsed = http::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("invalid outbound header name: {name:?}"))?;
        let value_parsed = http::header::HeaderValue::from_str(value)
            .map_err(|_| format!("invalid outbound header value for {name}"))?;
        builder = builder.header(name_parsed, value_parsed);
    }
    builder = builder.header("content-length", body_len.to_string());
    builder
        .body(())
        .map_err(|e| format!("invalid outbound request ({method} {path}): {e}"))
}

/// Send a request body on an h2 stream honouring flow control.
async fn h2_send_body(
    send_stream: &mut h2::SendStream<bytes::Bytes>,
    body: &[u8],
    timeout: Duration,
    label: &str,
) -> Result<(), String> {
    if body.is_empty() {
        return send_stream
            .send_data(bytes::Bytes::new(), true)
            .map_err(|e| format!("HTTP/2 send to {label}: {e}"));
    }
    let mut rest = bytes::Bytes::copy_from_slice(body);
    while !rest.is_empty() {
        send_stream.reserve_capacity(rest.len());
        let capacity = tokio::time::timeout(
            timeout,
            std::future::poll_fn(|cx| send_stream.poll_capacity(cx)),
        )
        .await
        .map_err(|_| {
            format!(
                "HTTP/2 send to {label}: timed out after {}ms",
                timeout.as_millis()
            )
        })?;
        match capacity {
            Some(Ok(0)) => continue,
            Some(Ok(cap)) => {
                let n = cap.min(rest.len());
                let piece = rest.split_to(n);
                let last = rest.is_empty();
                send_stream
                    .send_data(piece, last)
                    .map_err(|e| format!("HTTP/2 send to {label}: {e}"))?;
            }
            Some(Err(e)) => return Err(format!("HTTP/2 send to {label}: {e}")),
            None => return Err(format!("HTTP/2 send to {label}: stream closed")),
        }
    }
    Ok(())
}

type H2Response = http::Response<h2::RecvStream>;

const H2_CLIENT_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
/// Settings the gate sends itself; identical in intent to the `h2`
/// builder settings in [`h2_open`] (initial window, max header list),
/// whose duplicate preface+SETTINGS the gate stream swallows.
const H2_GATE_INITIAL_WINDOW: u32 = 256 * 1024;

/// Why the gate exists: `h2::client::Builder::handshake` does not
/// wait for the server's initial SETTINGS, so a provider that
/// negotiates `h2` then speaks garbage was only detected *after* the
/// request was submitted — too late to classify the failure as
/// pre-request and retry safely over HTTP/1.1 (the baseline test
/// `outbound_broken_h2_handshake_retries_http11_once` failed exactly
/// this way: "frame with invalid size" surfaced as a fatal response
/// error). The gate sends the client preface + SETTINGS itself and
/// validates that the server's first frame is a well-formed SETTINGS
/// frame (RFC 9113 §3.4 requires it to be first) *before* any
/// request bytes exist. That frame is then replayed to the `h2`
/// engine, and the engine's own preface+SETTINGS write is swallowed
/// so the server still sees exactly one preface. Any gate failure
/// is [`OutboundFailure::PreRequest`]: nothing but the preface was
/// sent, so the HTTP/1.1 retry cannot duplicate a request.
struct H2GateStream {
    /// Server SETTINGS frame read by the gate, replayed first.
    prefix: std::io::Cursor<Vec<u8>>,
    tls: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    /// Bytes of the engine's preface+SETTINGS still to swallow;
    /// `None` once swallowing is done. Buffered until the SETTINGS
    /// frame length is known.
    swallow_buf: Vec<u8>,
    swallow_remaining: Option<usize>,
    /// True until the engine's preface+SETTINGS has been swallowed.
    swallowing: bool,
}

impl tokio::io::AsyncRead for H2GateStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let pos = self.prefix.position() as usize;
        let inner = self.prefix.get_ref();
        if pos < inner.len() {
            let n = (inner.len() - pos).min(buf.remaining());
            buf.put_slice(&inner[pos..pos + n]);
            self.prefix.set_position((pos + n) as u64);
            return std::task::Poll::Ready(Ok(()));
        }
        std::pin::Pin::new(&mut self.tls).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for H2GateStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let mut consumed = 0usize;
        // Swallow the engine's preface+SETTINGS (the gate already
        // sent its own). Loop: one write may span the frame-header
        // boundary and beyond, and the remainder of that same write
        // is still settings payload, not forwardable bytes.
        while self.swallowing && consumed < buf.len() {
            let want = match self.swallow_remaining {
                Some(remaining) => remaining,
                None => H2_CLIENT_PREFACE.len() + 9,
            };
            let take = (want - self.swallow_buf.len()).min(buf.len() - consumed);
            self.swallow_buf
                .extend_from_slice(&buf[consumed..consumed + take]);
            consumed += take;
            if self.swallow_remaining.is_none()
                && self.swallow_buf.len() == H2_CLIENT_PREFACE.len() + 9
            {
                let b = &self.swallow_buf;
                if &b[..H2_CLIENT_PREFACE.len()] != H2_CLIENT_PREFACE
                    || b[H2_CLIENT_PREFACE.len() + 3] != 0x4
                {
                    return std::task::Poll::Ready(Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "h2 engine did not start with preface+SETTINGS",
                    )));
                }
                let len = ((b[24] as usize) << 16)
                    | ((b[25] as usize) << 8)
                    | b[26] as usize;
                self.swallow_remaining = Some(H2_CLIENT_PREFACE.len() + 9 + len);
            }
            if let Some(remaining) = self.swallow_remaining {
                if self.swallow_buf.len() >= remaining {
                    debug_assert_eq!(self.swallow_buf.len(), remaining);
                    self.swallow_buf.clear();
                    self.swallow_remaining = None;
                    self.swallowing = false;
                }
            }
        }
        if self.swallowing {
            return std::task::Poll::Ready(Ok(consumed));
        }
        if !self.swallow_buf.is_empty() && !self.swallowing {
            // Leftover tail from a coalesced write that could not go
            // out earlier; flush it before newer bytes.
            let pending = std::mem::take(&mut self.swallow_buf);
            match std::pin::Pin::new(&mut self.tls).poll_write(cx, &pending) {
                std::task::Poll::Ready(Ok(n)) if n == pending.len() => {}
                std::task::Poll::Ready(Ok(n)) => {
                    self.swallow_buf = pending[n..].to_vec();
                    return if consumed > 0 { std::task::Poll::Ready(Ok(consumed)) } else { std::task::Poll::Pending };
                }
                std::task::Poll::Ready(Err(e)) => {
                    self.swallow_buf = pending;
                    return std::task::Poll::Ready(Err(e));
                }
                std::task::Poll::Pending => {
                    self.swallow_buf = pending;
                    return if consumed > 0 {
                        std::task::Poll::Ready(Ok(consumed))
                    } else {
                        std::task::Poll::Pending
                    };
                }
            }
        }
        match std::pin::Pin::new(&mut self.tls).poll_write(cx, &buf[consumed..]) {
            std::task::Poll::Ready(Ok(n)) => {
                std::task::Poll::Ready(Ok(consumed + n))
            }
            other => {
                if consumed > 0 {
                    std::task::Poll::Ready(Ok(consumed))
                } else {
                    other
                }
            }
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.tls).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.tls).poll_shutdown(cx)
    }
}

/// Send preface+SETTINGS and validate the server's first frame.
/// See [`H2GateStream`] for why.
async fn h2_gate(
    mut tls: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    timeout: Duration,
    label: &str,
) -> Result<H2GateStream, OutboundFailure> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let pre = |msg: String| OutboundFailure::PreRequest(msg);
    // SETTINGS payload: INITIAL_WINDOW_SIZE (0x3), MAX_HEADER_LIST_SIZE (0x6).
    let mut hello = Vec::with_capacity(H2_CLIENT_PREFACE.len() + 9 + 12);
    hello.extend_from_slice(H2_CLIENT_PREFACE);
    hello.extend_from_slice(&[0, 0, 12, 0x4, 0, 0, 0, 0, 0]);
    hello.extend_from_slice(&0x3u16.to_be_bytes());
    hello.extend_from_slice(&H2_GATE_INITIAL_WINDOW.to_be_bytes());
    hello.extend_from_slice(&0x6u16.to_be_bytes());
    hello.extend_from_slice(&(MAX_TRANSPORT_HEAD as u32).to_be_bytes());
    tokio::time::timeout(timeout, tls.write_all(&hello))
        .await
        .map_err(|_| pre(format!("HTTP/2 handshake with {label}: timed out")))?
        .map_err(|e| pre(format!("HTTP/2 handshake with {label}: {e}")))?;
    let _ = tls.flush().await;
    let mut header = [0u8; 9];
    tokio::time::timeout(timeout, tls.read_exact(&mut header))
        .await
        .map_err(|_| {
            pre(format!(
                "HTTP/2 handshake with {label}: timed out after {}ms",
                timeout.as_millis()
            ))
        })?
        .map_err(|e| pre(format!("HTTP/2 handshake with {label}: {e}")))?;
    let len = ((header[0] as usize) << 16)
        | ((header[1] as usize) << 8)
        | header[2] as usize;
    let frame_type = header[3];
    let flags = header[4];
    let stream_id = u32::from_be_bytes([header[5], header[6], header[7], header[8]])
        & 0x7fff_ffff;
    if frame_type != 0x4 || stream_id != 0 || flags & 0x1 != 0
        || len % 6 != 0 || len > 6 * 64
    {
        return Err(pre(format!(
            "HTTP/2 handshake with {label}: first frame is not a valid \
             SETTINGS frame (type {frame_type:#x}, len {len})"
        )));
    }
    let mut prefix = header.to_vec();
    prefix.resize(9 + len, 0);
    tokio::time::timeout(timeout, tls.read_exact(&mut prefix[9..]))
        .await
        .map_err(|_| pre(format!("HTTP/2 handshake with {label}: timed out")))?
        .map_err(|e| pre(format!("HTTP/2 handshake with {label}: {e}")))?;
    Ok(H2GateStream {
        prefix: std::io::Cursor::new(prefix),
        tls,
        swallow_buf: Vec::new(),
        swallow_remaining: None,
        swallowing: true,
    })
}

/// Open one HTTP/2 request on an established TLS stream and await
/// the response head. The returned driver handle must be kept (and
/// eventually aborted/dropped) while the body is read.
async fn h2_open(
    tls: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    request: http::Request<()>,
    body: &[u8],
    timeout: Duration,
    label: &str,
) -> Result<(H2Response, tokio::task::JoinHandle<()>, tokio::task::JoinHandle<Result<(), String>>), OutboundFailure> {
    let gated = h2_gate(tls, timeout, label).await?;
    let mut builder = h2::client::Builder::new();
    builder
        .initial_window_size(H2_GATE_INITIAL_WINDOW)
        .max_header_list_size(MAX_TRANSPORT_HEAD as u32);
    let (send_request, connection) =
        tokio::time::timeout(timeout, builder.handshake(gated))
        .await
        .map_err(|_| {
            OutboundFailure::PreRequest(format!(
                "HTTP/2 handshake with {label}: timed out after {}ms",
                timeout.as_millis()
            ))
        })?
        .map_err(|e| {
            OutboundFailure::PreRequest(format!("HTTP/2 handshake with {label}: {e}"))
        })?;
    let driver = tokio::spawn(async move {
        let _ = connection.await;
    });
    let ready = tokio::time::timeout(timeout, send_request.ready())
        .await
        .map_err(|_| {
            OutboundFailure::PreRequest(format!(
                "HTTP/2 handshake with {label}: timed out after {}ms",
                timeout.as_millis()
            ))
        })?
        .map_err(|e| {
            OutboundFailure::PreRequest(format!("HTTP/2 handshake with {label}: {e}"))
        })?;
    let mut ready = ready;
    let (response, send_stream) = ready
        .send_request(request, false)
        .map_err(|e| OutboundFailure::Fatal(format!("HTTP/2 send to {label}: {e}")))?;
    // Body send runs as its own task racing the response head: a
    // provider may answer (e.g. 413) before consuming the whole
    // body, and flow control would then stall a sequential send
    // forever. If the head arrives first the send task is left
    // running (aborting it would reset the stream and could make
    // the provider discard its own response); the caller aborts it
    // once the response body is consumed.
    let body_owned = bytes::Bytes::copy_from_slice(body);
    let send_label = label.to_string();
    let mut send_task = tokio::spawn(async move {
        let mut send_stream = send_stream;
        h2_send_body(&mut send_stream, &body_owned, timeout, &send_label).await
    });
    let mut response = Box::pin(response);
    let response = tokio::select! {
        sent = &mut send_task => {
            match sent {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    driver.abort();
                    return Err(OutboundFailure::Fatal(e));
                }
                Err(e) => {
                    driver.abort();
                    return Err(OutboundFailure::Fatal(
                        format!("HTTP/2 send to {label}: {e}")));
                }
            }
            tokio::time::timeout(timeout, &mut response)
                .await
                .map_err(|_| OutboundFailure::Fatal(format!(
                    "HTTP/2 response from {label}: timed out after {}ms",
                    timeout.as_millis()
                )))?
                .map_err(|e| h2_head_failure(e, label))?
        }
        head = tokio::time::timeout(timeout, &mut response) => {
            head.map_err(|_| OutboundFailure::Fatal(format!(
                "HTTP/2 response from {label}: timed out after {}ms",
                timeout.as_millis()
            )))?
            .map_err(|e| h2_head_failure(e, label))?
        }
    };
    Ok((response, driver, send_task))
}

fn h2_head_failure(e: h2::Error, label: &str) -> OutboundFailure {
    // REFUSED_STREAM guarantees the request was not processed, so
    // the HTTP/1.1 retry cannot duplicate it.
    if e.reason() == Some(h2::Reason::REFUSED_STREAM) {
        OutboundFailure::PreRequest(format!("HTTP/2 stream refused by {label}: {e}"))
    } else {
        OutboundFailure::Fatal(format!("HTTP/2 response from {label}: {e}"))
    }
}

fn h2_response_headers(response: &H2Response) -> Vec<(String, String)> {
    response
        .headers()
        .iter()
        .map(|(k, v)| {
            (
                k.as_str().to_string(),
                String::from_utf8_lossy(v.as_bytes()).into_owned(),
            )
        })
        .collect()
}

/// One buffered HTTPS attempt. `offer_h2` selects the ALPN list;
/// the negotiated protocol decides the wire form either way.
#[allow(clippy::too_many_arguments)]
async fn https_buffered_once(
    method: &str,
    host: &str,
    port: u16,
    path: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    client_cert: Option<(&str, &str)>,
    offer_h2: bool,
    cancel: Option<&RequestCancel>,
    proxy: Option<&ProxyConfig>,
) -> Result<(HttpResponse, NegotiatedProtocol), OutboundFailure> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let label = format!("{host}:{port}");
    let alpn_list = if offer_h2 { ALPN_PROTOCOLS_H2 } else { ALPN_PROTOCOLS };
    let config = client_config_alpn(extra_ca_pem, client_cert, alpn_list)
        .map_err(OutboundFailure::Fatal)?;
    if let Some(cancel) = cancel {
        // Fatal, never PreRequest: a cancelled attempt must not be
        // resubmitted by the safe HTTP/1.1 retry.
        cancel.check().map_err(OutboundFailure::Fatal)?;
    }
    let (mut tls, alpn, _shutdown) =
        tls_connect_cancellable(host, port, config, timeout, cancel, proxy)
            .await
            .map_err(OutboundFailure::Fatal)?;
    if let Some(cancel) = cancel {
        cancel.check().map_err(OutboundFailure::Fatal)?;
    }
    if alpn.as_deref() == Some(b"h2".as_slice()) {
        let request = h2_request_head(method, host, port, path, headers, body.len())
            .map_err(OutboundFailure::Fatal)?;
        let (response, driver, send_task) =
            h2_open(tls, request, body, timeout, &label).await?;
        if let Some(cancel) = cancel {
            cancel.mark_fully_sent();
        }
        let status = response.status().as_u16();
        let resp_headers = h2_response_headers(&response);
        let mut stream = response.into_body();
        let mut raw: Vec<u8> = Vec::new();
        let collect = async {
            while let Some(chunk) =
                tokio::time::timeout(timeout, stream.data()).await.map_err(|_| {
                    format!(
                        "HTTP/2 read from {label}: timed out after {}ms",
                        timeout.as_millis()
                    )
                })?
            {
                let chunk =
                    chunk.map_err(|e| format!("HTTP/2 read from {label}: {e}"))?;
                let len = chunk.len();
                if raw.len() + len > MAX_OUTBOUND_RESPONSE_BODY {
                    return Err(format!(
                        "upstream response from {label} exceeds {} bytes",
                        MAX_OUTBOUND_RESPONSE_BODY
                    ));
                }
                raw.extend_from_slice(&chunk);
                let _ = stream.flow_control().release_capacity(len);
            }
            Ok::<(), String>(())
        }
        .await;
        driver.abort();
        send_task.abort();
        collect.map_err(OutboundFailure::Fatal)?;
        return Ok((
            HttpResponse {
                status,
                headers: resp_headers,
                body: String::from_utf8_lossy(&raw).into_owned(),
                body_bytes: raw,
            },
            NegotiatedProtocol::Http2,
        ));
    }
    // HTTP/1.1 (negotiated, or no ALPN offered by the provider):
    // the exact pre-wave-10 wire form.
    let req = build_request_bytes(method, path, host, port, 443, headers, body);
    tokio::time::timeout(timeout, tls.write_all(&req))
        .await
        .map_err(|_| {
            OutboundFailure::Fatal(format!(
                "TLS write to {label}: timed out after {}ms",
                timeout.as_millis()
            ))
        })?
        .map_err(|e| OutboundFailure::Fatal(format!("TLS write to {label}: {e}")))?;
    if let Some(cancel) = cancel {
        cancel.mark_fully_sent();
    }
    let _ = tls.flush().await;
    let mut raw: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 8192];
    loop {
        if response_complete(&raw) {
            break;
        }
        if raw.len() > MAX_OUTBOUND_RESPONSE_BODY + MAX_TRANSPORT_HEAD {
            return Err(OutboundFailure::Fatal(format!(
                "upstream response from {label} exceeds {} bytes",
                MAX_OUTBOUND_RESPONSE_BODY
            )));
        }
        match tokio::time::timeout(timeout, tls.read(&mut tmp)).await {
            Err(_) => {
                return Err(OutboundFailure::Fatal(format!(
                    "TLS read from {label}: timed out after {}ms",
                    timeout.as_millis()
                )))
            }
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => raw.extend_from_slice(&tmp[..n]),
            // A peer closing without close_notify after a complete-
            // looking response is tolerated, as before.
            Ok(Err(_)) if !raw.is_empty() => break,
            Ok(Err(e)) => {
                return Err(OutboundFailure::Fatal(format!(
                    "TLS read from {label}: {e}"
                )))
            }
        }
    }
    let resp = parse_http_response_bytes(&raw)
        .map_err(|e| OutboundFailure::Fatal(format!("TLS {e}")))?;
    Ok((resp, NegotiatedProtocol::Http11))
}

/// Buffered HTTPS with ALPN negotiation and the one safe HTTP/1.1
/// retry (see [`OutboundFailure`]).
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn https_request_negotiated_inner(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    client_cert: Option<(&str, &str)>,
    cancel: Option<&RequestCancel>,
    proxy: Option<&ProxyConfig>,
) -> Result<(HttpResponse, NegotiatedProtocol), String> {
    https_request_negotiated_inner_bytes(
        method, url, headers, body.unwrap_or("").as_bytes(), timeout,
        extra_ca_pem, client_cert, cancel, proxy)
}

#[allow(clippy::too_many_arguments)]
fn https_request_negotiated_inner_bytes(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    client_cert: Option<(&str, &str)>,
    cancel: Option<&RequestCancel>,
    proxy: Option<&ProxyConfig>,
) -> Result<(HttpResponse, NegotiatedProtocol), String> {
    let (host, port, path) = parse_https_url(url)?;
    let runtime = transport_runtime()?;
    runtime.block_on(async {
        match https_buffered_once(
            method, &host, port, &path, headers, body, timeout,
            extra_ca_pem, client_cert, true, cancel, proxy,
        )
        .await
        {
            Ok(done) => Ok(done),
            // A cancelled attempt is never resubmitted, even when
            // the failure was pre-request.
            Err(OutboundFailure::PreRequest(_))
                if cancel.is_some_and(|c| c.is_cancelled()) =>
            {
                Err(REQUEST_CANCELLED.to_string())
            }
            Err(OutboundFailure::PreRequest(first)) => https_buffered_once(
                method, &host, port, &path, headers, body, timeout,
                extra_ca_pem, client_cert, false, cancel, proxy,
            )
            .await
            .map_err(|second| {
                format!(
                    "{} (HTTP/1.1 retry after HTTP/2 failure also failed; \
                     first failure: {first})",
                    second.into_message()
                )
            }),
            Err(fatal) => Err(fatal.into_message()),
        }
    })
}

/// [`https_request_with_headers`] discarding the headers (kept for
/// callers that only need status + body).
pub fn https_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
) -> Result<(u16, String), String> {
    let resp = https_request_with_headers(method, url, headers, body, timeout, extra_ca_pem)?;
    Ok((resp.status, resp.body))
}

/// Minimal plain-HTTP/1.1 client returning status, headers and body.
/// Implemented here rather than via core's lean client precisely so
/// response headers survive (Retry-After, SSE content type).
pub fn http_request_with_headers(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
) -> Result<HttpResponse, String> {
    http_request_with_headers_cancellable(method, url, headers, body, timeout, None)
}

/// [`http_request_with_headers`] with a [`RequestCancel`]. The
/// cancellable form also bounds the connect phase by `timeout`
/// (the plain form historically used the OS connect timeout).
pub fn http_request_with_headers_cancellable(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    cancel: Option<&RequestCancel>,
) -> Result<HttpResponse, String> {
    http_request_proxied(method, url, headers, body, timeout, cancel, None)
}

/// [`http_request_with_headers_cancellable`] through a proxy
/// (wave 18): an HTTP proxy receives the absolute-URI request form
/// plus `Proxy-Authorization`; a SOCKS5 proxy tunnels and the
/// origin form is used. A proxy failure is a transport error, so
/// provider failover treats it like any unreachable upstream.
#[allow(clippy::too_many_arguments)]
pub fn http_request_proxied(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    cancel: Option<&RequestCancel>,
    proxy: Option<&ProxyConfig>,
) -> Result<HttpResponse, String> {
    http_request_proxied_bytes(
        method, url, headers, body.unwrap_or("").as_bytes(), timeout, cancel, proxy)
}

/// [`http_request_proxied`] with a binary body (multipart media
/// uploads, wave 18).
#[allow(clippy::too_many_arguments)]
pub fn http_request_proxied_bytes(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
    cancel: Option<&RequestCancel>,
    proxy: Option<&ProxyConfig>,
) -> Result<HttpResponse, String> {
    let (host, port, path) = parse_http_url(url)?;
    if let Some(cancel) = cancel {
        cancel.check()?;
    }
    // HTTP proxy + plain HTTP: absolute-URI form, no tunnel.
    let absolute_form = proxy.filter(|p| !p.is_socks());
    let mut sock = match (proxy, absolute_form) {
        (Some(proxy), Some(_)) => connect_std_cancellable(
            &proxy.host, proxy.port, timeout, cancel)
            .map_err(|e| format!("proxy {} connect failed: {e}", proxy.redacted()))?,
        (Some(proxy), None) => proxy_connect(proxy, &host, port, timeout, cancel)?,
        (None, _) => match cancel {
            Some(cancel) => connect_std_cancellable(&host, port, timeout, Some(cancel))?,
            None => match pinned_addrs(&host, port) {
                Some(addrs) => {
                    let mut last_err = None;
                    let mut connected = None;
                    for addr in &addrs {
                        match TcpStream::connect_timeout(addr, timeout) {
                            Ok(sock) => {
                                connected = Some(sock);
                                break;
                            }
                            Err(e) => last_err = Some(e),
                        }
                    }
                    match connected {
                        Some(sock) => Ok(sock),
                        None => Err(last_err.unwrap_or_else(|| {
                            std::io::Error::new(
                                std::io::ErrorKind::NotFound,
                                "no pinned addresses",
                            )
                        })),
                    }
                }
                None => TcpStream::connect((host.as_str(), port)),
            }
                .map_err(|e| format!("connect {host}:{port}: {e}"))?,
        },
    };
    let _ = sock.set_read_timeout(Some(timeout));
    let _ = sock.set_write_timeout(Some(timeout));
    if let Some(cancel) = cancel {
        cancel.register_socket(&sock);
        cancel.check()?;
    }
    let mut owned_headers: Vec<(String, String)>;
    let (target, req_headers): (&str, &[(String, String)]) = match absolute_form {
        Some(proxy) => {
            owned_headers = headers.to_vec();
            if let Some(auth) = proxy.basic_auth() {
                owned_headers.push(("Proxy-Authorization".into(), auth));
            }
            owned_headers.push(("Proxy-Connection".into(), "close".into()));
            (url, &owned_headers)
        }
        None => (&path, headers),
    };
    let req = build_request_bytes(method, target, &host, port, 80, req_headers, body);
    sock.write_all(&req)
        .map_err(|e| format!("write to {host}:{port}: {e}"))?;
    if let Some(cancel) = cancel {
        cancel.mark_fully_sent();
    }
    let _ = sock.flush();
    let result = read_http_response(&mut sock, &format!("{host}:{port}"), false);
    match (result, cancel) {
        (Err(_), Some(cancel)) if cancel.is_cancelled() => {
            Err(REQUEST_CANCELLED.to_string())
        }
        (result, _) => result,
    }
}

/// Dispatch on scheme, returning the full response (headers included):
/// http:// plain, https:// via rustls (verified).
pub fn http_or_https_request_with_headers(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
) -> Result<HttpResponse, String> {
    if url.starts_with("https://") {
        https_request_with_headers(method, url, headers, body, timeout, extra_ca_pem)
    } else if url.starts_with("http://") {
        http_request_with_headers(method, url, headers, body, timeout)
    } else {
        Err(format!("unsupported URL scheme: {url}"))
    }
}

/// [`http_or_https_request_with_headers`] also reporting the
/// negotiated protocol. Plain `http://` always reports `http/1.1`.
pub fn http_or_https_request_negotiated(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
) -> Result<(HttpResponse, NegotiatedProtocol), String> {
    http_or_https_request_negotiated_cancellable(
        method, url, headers, body, timeout, extra_ca_pem, None)
}

/// [`http_or_https_request_negotiated`] with a [`RequestCancel`]
/// (wave 14 hedging: abort a losing attempt's socket promptly;
/// see [`RequestCancel`] for the exact semantics).
#[allow(clippy::too_many_arguments)]
pub fn http_or_https_request_negotiated_cancellable(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    cancel: Option<&RequestCancel>,
) -> Result<(HttpResponse, NegotiatedProtocol), String> {
    if url.starts_with("https://") {
        match cancel {
            Some(cancel) => https_request_negotiated_cancellable(
                method, url, headers, body, timeout, extra_ca_pem, cancel),
            None => https_request_negotiated(method, url, headers, body, timeout, extra_ca_pem),
        }
    } else if url.starts_with("http://") {
        Ok((
            http_request_with_headers_cancellable(
                method, url, headers, body, timeout, cancel)?,
            NegotiatedProtocol::Http11,
        ))
    } else {
        Err(format!("unsupported URL scheme: {url}"))
    }
}


/// [`http_or_https_request_with_headers`] through a proxy (wave 18).
#[allow(clippy::too_many_arguments)]
pub fn http_or_https_request_with_headers_proxied(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> Result<HttpResponse, String> {
    http_or_https_request_negotiated_cancellable_proxied(
        method, url, headers, body, timeout, extra_ca_pem, None, proxy)
    .map(|(resp, _protocol)| resp)
}

/// [`http_or_https_request_negotiated_cancellable`] through a
/// proxy (wave 18): HTTPS tunnels (CONNECT/SOCKS5) then verifies
/// TLS against the origin host; plain HTTP uses absolute-URI form
/// for HTTP proxies and a tunnel for SOCKS5.
#[allow(clippy::too_many_arguments)]
pub fn http_or_https_request_negotiated_cancellable_proxied(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    cancel: Option<&RequestCancel>,
    proxy: Option<&ProxyConfig>,
) -> Result<(HttpResponse, NegotiatedProtocol), String> {
    if url.starts_with("https://") {
        https_request_negotiated_inner(
            method, url, headers, body, timeout, extra_ca_pem, None, cancel, proxy)
        .map_err(|e| {
            if cancel.is_some_and(|c| c.is_cancelled()) {
                REQUEST_CANCELLED.to_string()
            } else {
                e
            }
        })
    } else if url.starts_with("http://") {
        Ok((
            http_request_proxied(method, url, headers, body, timeout, cancel, proxy)?,
            NegotiatedProtocol::Http11,
        ))
    } else {
        Err(format!("unsupported URL scheme: {url}"))
    }
}


/// Binary-body form of
/// [`http_or_https_request_negotiated_cancellable_proxied`]
/// (multipart media uploads; response bytes in `body_bytes`).
#[allow(clippy::too_many_arguments)]
pub fn http_or_https_request_proxied_bytes(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> Result<HttpResponse, String> {
    if url.starts_with("https://") {
        https_request_negotiated_inner_bytes(
            method, url, headers, body, timeout, extra_ca_pem, None, None, proxy)
        .map(|(resp, _protocol)| resp)
    } else if url.starts_with("http://") {
        http_request_proxied_bytes(method, url, headers, body, timeout, None, proxy)
    } else {
        Err(format!("unsupported URL scheme: {url}"))
    }
}

/// [`http_or_https_request_with_headers`] discarding the headers.
pub fn http_or_https_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
) -> Result<(u16, String), String> {
    let resp = http_or_https_request_with_headers(
        method, url, headers, body, timeout, extra_ca_pem)?;
    Ok((resp.status, resp.body))
}

// ---------------------------------------------------------------------------
// Streaming HTTPS provider client (wave 10)
//
// `open_https_stream` is the streaming twin of the buffered client
// above: same ALPN negotiation (`h2` preferred, `http/1.1`
// fallback, one safe pre-request HTTP/1.1 retry), but the response
// body is forwarded incrementally — HTTP/2 DATA frames as they
// arrive, HTTP/1.1 chunked/length/EOF bodies decoded piece by
// piece — through a bounded channel to a synchronous `Read`, so
// the existing pump/SSE logic consumes either protocol unchanged
// and a slow client back-pressures the provider instead of
// buffering the whole generation.
// ---------------------------------------------------------------------------

/// An opened streaming HTTPS response: head parsed, body streaming.
pub struct HttpsStream {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// Protocol that actually carried the call (`h2` or `http/1.1`).
    pub protocol: NegotiatedProtocol,
    /// Decoded response body (chunked/length framing already
    /// removed on HTTP/1.1; DATA-frame payloads on HTTP/2).
    pub body: Box<dyn Read + Send>,
    /// Clone of the raw socket: shutting it down cancels the
    /// upstream request on either protocol.
    pub socket: TcpStream,
}

enum StreamMsg {
    Head {
        status: u16,
        headers: Vec<(String, String)>,
        protocol: NegotiatedProtocol,
        socket: TcpStream,
    },
    Data(Vec<u8>),
    End,
    Err(String),
}

struct ChannelReader {
    rx: std::sync::mpsc::Receiver<StreamMsg>,
    buf: std::collections::VecDeque<u8>,
    done: bool,
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        loop {
            if !self.buf.is_empty() {
                let n = out.len().min(self.buf.len());
                for slot in &mut out[..n] {
                    *slot = self.buf.pop_front().expect("checked non-empty");
                }
                return Ok(n);
            }
            if self.done {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(StreamMsg::Data(data)) => self.buf.extend(data),
                Ok(StreamMsg::End) => self.done = true,
                Ok(StreamMsg::Err(message)) => {
                    self.done = true;
                    return Err(std::io::Error::other(message));
                }
                // A second head / closed channel without End means
                // the producer died mid-stream: surface it, never
                // pretend the body ended cleanly.
                Ok(StreamMsg::Head { .. }) => {
                    self.done = true;
                    return Err(std::io::Error::other(
                        "upstream stream protocol error (duplicate head)",
                    ));
                }
                Err(_) => {
                    self.done = true;
                    return Err(std::io::Error::other(
                        "upstream stream ended unexpectedly",
                    ));
                }
            }
        }
    }
}

/// Open a streaming HTTPS request and return once the response head
/// is parsed; the body then streams incrementally. `timeout` bounds
/// connect, handshake, request write, head read and each body read
/// (idle), not the total stream duration.
pub fn open_https_stream(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
) -> Result<HttpsStream, String> {
    open_https_stream_cancellable(method, url, headers, body, timeout, extra_ca_pem, None)
}

/// [`open_https_stream`] with a [`RequestCancel`] (wave 15 streaming
/// hedging): cancelling shuts the socket down in the connect,
/// handshake, head-read and body phases, suppresses the safe
/// HTTP/1.1 retry (a cancelled attempt is never resubmitted), and
/// tracks whether the request was fully sent for honest monitor
/// accounting, exactly like the buffered cancellable transport.
#[allow(clippy::too_many_arguments)]
pub fn open_https_stream_cancellable(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    cancel: Option<RequestCancel>,
) -> Result<HttpsStream, String> {
    open_https_stream_proxied(method, url, headers, body, timeout, extra_ca_pem, cancel, None)
}

/// [`open_https_stream_cancellable`] through a proxy tunnel
/// (wave 18): CONNECT/SOCKS5 first, then verified TLS to the
/// origin host over the tunnel, streaming unchanged.
#[allow(clippy::too_many_arguments)]
pub fn open_https_stream_proxied(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    cancel: Option<RequestCancel>,
    proxy: Option<ProxyConfig>,
) -> Result<HttpsStream, String> {
    if let Some(cancel) = &cancel {
        cancel.check()?;
    }
    let (host, port, path) = parse_https_url(url)?;
    let mut headers: Vec<(String, String)> = headers.to_vec();
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("accept")) {
        headers.push((
            "Accept".into(),
            "text/event-stream, application/json".into(),
        ));
    }
    let method = method.to_string();
    let body = body.unwrap_or("").to_string();
    let extra_ca_pem = extra_ca_pem.map(str::to_string);
    let cancel_thread = cancel.clone();
    let proxy_thread = proxy;
    let (tx, rx) = std::sync::mpsc::sync_channel::<StreamMsg>(32);
    std::thread::Builder::new()
        .name("gateway-upstream-stream".into())
        .spawn(move || {
            let runtime = match transport_runtime() {
                Ok(runtime) => runtime,
                Err(e) => {
                    let _ = tx.send(StreamMsg::Err(e));
                    return;
                }
            };
            runtime.block_on(async {
                let mut head_sent = false;
                let first = https_stream_once(
                    &method, &host, port, &path, &headers, &body, timeout,
                    extra_ca_pem.as_deref(), true, &tx, &mut head_sent,
                    cancel_thread.as_ref(), proxy_thread.as_ref(),
                )
                .await;
                match first {
                    Ok(()) => {}
                    // A cancelled attempt is never resubmitted, even
                    // when the failure was pre-request.
                    Err(OutboundFailure::PreRequest(_))
                        if !head_sent
                            && cancel_thread
                                .as_ref()
                                .is_some_and(|c| c.is_cancelled()) =>
                    {
                        let _ = tx.send(StreamMsg::Err(
                            REQUEST_CANCELLED.to_string(),
                        ));
                    }
                    Err(OutboundFailure::PreRequest(_)) if !head_sent => {
                        // Nothing was submitted (or REFUSED_STREAM):
                        // one retry offering only HTTP/1.1.
                        if let Err(second) = https_stream_once(
                            &method, &host, port, &path, &headers, &body,
                            timeout, extra_ca_pem.as_deref(), false, &tx,
                            &mut head_sent, cancel_thread.as_ref(),
                            proxy_thread.as_ref(),
                        )
                        .await
                        {
                            if !head_sent {
                                let _ = tx.send(StreamMsg::Err(
                                    second.into_message(),
                                ));
                            }
                        }
                    }
                    Err(failure) => {
                        if !head_sent {
                            let _ = tx.send(StreamMsg::Err(
                                failure.into_message(),
                            ));
                        }
                    }
                }
            });
        })
        .map_err(|e| format!("upstream stream thread: {e}"))?;
    match rx.recv() {
        Ok(StreamMsg::Head { status, headers, protocol, socket }) => Ok(HttpsStream {
            status,
            headers,
            protocol,
            body: Box::new(ChannelReader {
                rx,
                buf: std::collections::VecDeque::new(),
                done: false,
            }),
            socket,
        }),
        Ok(StreamMsg::Err(message)) => Err(
            if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                REQUEST_CANCELLED.to_string()
            } else {
                message
            },
        ),
        Ok(_) => Err("upstream stream protocol error (body before head)".into()),
        Err(_) => Err(
            if cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                REQUEST_CANCELLED.to_string()
            } else {
                "upstream stream ended before response head".into()
            },
        ),
    }
}

#[allow(clippy::too_many_arguments)]
async fn https_stream_once(
    method: &str,
    host: &str,
    port: u16,
    path: &str,
    headers: &[(String, String)],
    body: &str,
    timeout: Duration,
    extra_ca_pem: Option<&str>,
    offer_h2: bool,
    tx: &std::sync::mpsc::SyncSender<StreamMsg>,
    head_sent: &mut bool,
    cancel: Option<&RequestCancel>,
    proxy: Option<&ProxyConfig>,
) -> Result<(), OutboundFailure> {
    let label = format!("{host}:{port}");
    let alpn_list = if offer_h2 { ALPN_PROTOCOLS_H2 } else { ALPN_PROTOCOLS };
    let config = client_config_alpn(extra_ca_pem, None, alpn_list)
        .map_err(OutboundFailure::Fatal)?;
    if let Some(cancel) = cancel {
        // Fatal, never PreRequest: no resubmission after cancel.
        cancel.check().map_err(OutboundFailure::Fatal)?;
    }
    let (tls, alpn, socket) =
        tls_connect_cancellable(host, port, config, timeout, cancel, proxy)
            .await
            .map_err(OutboundFailure::Fatal)?;
    if let Some(cancel) = cancel {
        cancel.check().map_err(OutboundFailure::Fatal)?;
    }
    if alpn.as_deref() == Some(b"h2".as_slice()) {
        let request = h2_request_head(method, host, port, path, headers, body.len())
            .map_err(OutboundFailure::Fatal)?;
        let (response, driver, send_task) =
            h2_open(tls, request, body.as_bytes(), timeout, &label).await?;
        if let Some(cancel) = cancel {
            cancel.mark_fully_sent();
        }
        let status = response.status().as_u16();
        let resp_headers = h2_response_headers(&response);
        if tx
            .send(StreamMsg::Head {
                status,
                headers: resp_headers,
                protocol: NegotiatedProtocol::Http2,
                socket,
            })
            .is_err()
        {
            driver.abort();
            send_task.abort();
            return Ok(()); // caller gone before the head
        }
        *head_sent = true;
        let mut stream = response.into_body();
        let result = loop {
            match tokio::time::timeout(timeout, stream.data()).await {
                Err(_) => {
                    break Err(format!(
                        "HTTP/2 read from {label}: timed out after {}ms",
                        timeout.as_millis()
                    ))
                }
                Ok(None) => break Ok(()),
                Ok(Some(Err(e))) => {
                    break Err(format!("HTTP/2 read from {label}: {e}"))
                }
                Ok(Some(Ok(chunk))) => {
                    let len = chunk.len();
                    let _ = stream.flow_control().release_capacity(len);
                    if !chunk.is_empty()
                        && tx.send(StreamMsg::Data(chunk.to_vec())).is_err()
                    {
                        break Ok(()); // caller dropped the body: cancel
                    }
                }
            }
        };
        driver.abort();
        send_task.abort();
        let _ = tx.send(match result {
            Ok(()) => StreamMsg::End,
            Err(message) => StreamMsg::Err(message),
        });
        return Ok(());
    }
    https_stream_http11(
        tls, socket, method, host, port, path, headers, body, timeout, tx,
        head_sent, cancel,
    )
    .await
}

/// Buffered async reader over the TLS stream for the HTTP/1.1
/// streaming path (head parse + incremental body decoding).
struct AsyncBuf {
    tls: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    buf: std::collections::VecDeque<u8>,
}

impl AsyncBuf {
    /// Fill the buffer once. `Ok(0)` = clean EOF.
    async fn fill(&mut self, timeout: Duration, label: &str) -> Result<usize, String> {
        use tokio::io::AsyncReadExt as _;
        let mut tmp = [0u8; 8192];
        match tokio::time::timeout(timeout, self.tls.read(&mut tmp)).await {
            Err(_) => Err(format!(
                "TLS read from {label}: timed out after {}ms",
                timeout.as_millis()
            )),
            Ok(Ok(n)) => {
                self.buf.extend(&tmp[..n]);
                Ok(n)
            }
            // Close without close_notify after some bytes: treat as
            // EOF (the buffered path tolerates the same); with no
            // bytes at all it is a real error, surfaced by callers
            // as a truncated head/body.
            Ok(Err(_)) => Ok(0),
        }
    }

    async fn read_line(
        &mut self,
        timeout: Duration,
        label: &str,
    ) -> Result<Option<String>, String> {
        loop {
            if let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=pos).collect();
                return Ok(Some(
                    String::from_utf8_lossy(&line)
                        .trim_end_matches(['\r', '\n'])
                        .to_string(),
                ));
            }
            if self.buf.len() > MAX_TRANSPORT_HEAD {
                return Err(format!("upstream line too long from {label}"));
            }
            if self.fill(timeout, label).await? == 0 {
                if self.buf.is_empty() {
                    return Ok(None);
                }
                let line: Vec<u8> = self.buf.drain(..).collect();
                return Ok(Some(
                    String::from_utf8_lossy(&line).trim().to_string(),
                ));
            }
        }
    }

    /// Up to `max` body bytes as soon as any are available.
    async fn read_piece(
        &mut self,
        max: usize,
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<u8>, String> {
        if self.buf.is_empty() && self.fill(timeout, label).await? == 0 {
            return Ok(Vec::new());
        }
        let n = max.min(self.buf.len());
        Ok(self.buf.drain(..n).collect())
    }

    async fn read_exact_vec(
        &mut self,
        n: usize,
        timeout: Duration,
        label: &str,
    ) -> Result<Vec<u8>, String> {
        while self.buf.len() < n {
            if self.fill(timeout, label).await? == 0 {
                break;
            }
        }
        let take = n.min(self.buf.len());
        Ok(self.buf.drain(..take).collect())
    }
}

#[allow(clippy::too_many_arguments)]
async fn https_stream_http11(
    mut tls: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    socket: TcpStream,
    method: &str,
    host: &str,
    port: u16,
    path: &str,
    headers: &[(String, String)],
    body: &str,
    timeout: Duration,
    tx: &std::sync::mpsc::SyncSender<StreamMsg>,
    head_sent: &mut bool,
    cancel: Option<&RequestCancel>,
) -> Result<(), OutboundFailure> {
    use tokio::io::AsyncWriteExt as _;
    let label = format!("{host}:{port}");
    if let Some(cancel) = cancel {
        cancel.check().map_err(OutboundFailure::Fatal)?;
    }
    let req = build_request(method, path, host, port, 443, headers, body);
    tokio::time::timeout(timeout, tls.write_all(req.as_bytes()))
        .await
        .map_err(|_| {
            OutboundFailure::Fatal(format!(
                "TLS write to {label}: timed out after {}ms",
                timeout.as_millis()
            ))
        })?
        .map_err(|e| OutboundFailure::Fatal(format!("TLS write to {label}: {e}")))?;
    if let Some(cancel) = cancel {
        cancel.mark_fully_sent();
    }
    let _ = tls.flush().await;
    let mut reader = AsyncBuf { tls, buf: std::collections::VecDeque::new() };
    // Response head, skipping interim 1xx heads.
    let (status, resp_headers) = loop {
        let mut head_bytes: Vec<u8> = Vec::new();
        let head_end = loop {
            let buffered: Vec<u8> = reader.buf.iter().copied().collect();
            let crlf = find_subslice(&buffered, b"\r\n\r\n").map(|p| p + 4);
            let lf = find_subslice(&buffered, b"\n\n").map(|p| p + 2);
            if let Some(end) = [crlf, lf].into_iter().flatten().min() {
                break end;
            }
            if reader.buf.len() > MAX_TRANSPORT_HEAD {
                return Err(OutboundFailure::Fatal(format!(
                    "upstream response head too large from {label}"
                )));
            }
            if reader.fill(timeout, &label).await.map_err(OutboundFailure::Fatal)? == 0 {
                return Err(OutboundFailure::Fatal(format!(
                    "upstream {label} closed before response head ({} bytes)",
                    reader.buf.len()
                )));
            }
        };
        head_bytes.extend(reader.buf.drain(..head_end));
        let head = String::from_utf8_lossy(&head_bytes).into_owned();
        let mut lines = head.lines();
        let status_line = lines.next().unwrap_or("");
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| {
                OutboundFailure::Fatal(format!(
                    "malformed HTTP response from {label}: {}",
                    status_line.chars().take(120).collect::<String>()
                ))
            })?;
        if (100..200).contains(&status) && status != 101 {
            continue;
        }
        let mut resp_headers = Vec::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let k = k.trim();
                if !k.is_empty() {
                    resp_headers.push((k.to_string(), v.trim().to_string()));
                }
            }
        }
        break (status, resp_headers);
    };
    if tx
        .send(StreamMsg::Head {
            status,
            headers: resp_headers.clone(),
            protocol: NegotiatedProtocol::Http11,
            socket,
        })
        .is_err()
    {
        return Ok(()); // caller gone before the head
    }
    *head_sent = true;
    let header = |name: &str| {
        resp_headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    };
    // Decode the body incrementally; every piece is forwarded as
    // soon as it arrives (SSE timing preserved).
    let result: Result<(), String> = async {
        if matches!(status, 204 | 304) {
            return Ok(());
        }
        if header("transfer-encoding")
            .map(|v| v.to_ascii_lowercase().contains("chunked"))
            .unwrap_or(false)
        {
            loop {
                let Some(line) = reader.read_line(timeout, &label).await? else {
                    return Err(format!("truncated chunked body from {label}"));
                };
                let size = usize::from_str_radix(
                    line.split(';').next().unwrap_or("").trim(),
                    16,
                )
                .map_err(|_| format!("bad chunk size from {label}: {line:?}"))?;
                if size > 16 * 1024 * 1024 {
                    return Err(format!("upstream chunk too large from {label}"));
                }
                if size == 0 {
                    // Trailers until a blank line (or EOF).
                    loop {
                        match reader.read_line(timeout, &label).await? {
                            Some(line) if !line.is_empty() => continue,
                            _ => break,
                        }
                    }
                    return Ok(());
                }
                let mut remaining = size;
                while remaining > 0 {
                    let piece = reader.read_piece(remaining, timeout, &label).await?;
                    if piece.is_empty() {
                        return Err(format!("truncated chunked body from {label}"));
                    }
                    remaining -= piece.len();
                    if tx.send(StreamMsg::Data(piece)).is_err() {
                        return Ok(()); // caller dropped the body
                    }
                }
                // Chunk-terminating CRLF.
                let crlf = reader.read_exact_vec(2, timeout, &label).await?;
                if crlf.len() < 2 {
                    return Err(format!("truncated chunked body from {label}"));
                }
            }
        } else if let Some(len) =
            header("content-length").and_then(|v| v.trim().parse::<usize>().ok())
        {
            let mut remaining = len;
            while remaining > 0 {
                let piece = reader.read_piece(remaining, timeout, &label).await?;
                if piece.is_empty() {
                    return Err(format!(
                        "truncated body from {label}: {remaining} bytes missing"
                    ));
                }
                remaining -= piece.len();
                if tx.send(StreamMsg::Data(piece)).is_err() {
                    return Ok(());
                }
            }
            Ok(())
        } else {
            loop {
                let piece = reader.read_piece(8192, timeout, &label).await?;
                if piece.is_empty() {
                    return Ok(());
                }
                if tx.send(StreamMsg::Data(piece)).is_err() {
                    return Ok(());
                }
            }
        }
    }
    .await;
    let _ = tx.send(match result {
        Ok(()) => StreamMsg::End,
        Err(message) => StreamMsg::Err(message),
    });
    Ok(())
}


fn parse_http_response_bytes(raw: &[u8]) -> Result<HttpResponse, String> {
    // Skip interim 1xx heads (e.g. 100 Continue); the final response
    // follows. 101 Switching Protocols is final. Byte-accurate so
    // binary media bodies survive verbatim in `body_bytes`.
    let mut raw = raw;
    loop {
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n");
        let (head_bytes, payload): (&[u8], &[u8]) = match split {
            Some(pos) => (&raw[..pos], &raw[pos + 4..]),
            None => (raw, &[]),
        };
        let head = String::from_utf8_lossy(head_bytes);
        let status: u16 = head
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| {
                format!("malformed HTTP response: {}", head.chars().take(120).collect::<String>())
            })?;
        if (100..200).contains(&status) && status != 101 && !payload.is_empty() {
            raw = payload;
            continue;
        }
        let mut headers = Vec::new();
        for line in head.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':') {
                let k = k.trim();
                if !k.is_empty() {
                    headers.push((k.to_string(), v.trim().to_string()));
                }
            }
        }
        let chunked = headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
        });
        let body_bytes: Vec<u8> = if chunked {
            dechunk_bytes(payload)
        } else if let Some(len) = headers.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
        {
            payload[..len.min(payload.len())].to_vec()
        } else {
            payload.to_vec()
        };
        let body = String::from_utf8_lossy(&body_bytes).into_owned();
        return Ok(HttpResponse { status, headers, body, body_bytes });
    }
}

fn dechunk_bytes(s: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut rest = s;
    loop {
        let Some(nl) = rest.windows(2).position(|w| w == b"\r\n") else { break };
        let size_str = String::from_utf8_lossy(&rest[..nl]);
        let size = usize::from_str_radix(
            size_str.split(';').next().unwrap_or("").trim(), 16)
            .unwrap_or(0);
        if size == 0 {
            break;
        }
        let start = nl + 2;
        let end = (start + size).min(rest.len());
        out.extend_from_slice(&rest[start..end]);
        rest = &rest[(end + 2).min(rest.len())..];
    }
    out
}


// ---------------------------------------------------------------------------
// HTTP/2 transport (wave 9)
//
// One synchronous HTTP/1.1 handler serves every transport: HTTP/1.1
// over TLS, HTTP/2 over TLS (ALPN `h2`), and cleartext h2c with prior
// knowledge. Each request is translated to the HTTP/1.1 wire form the
// handler already parses and run on a blocking thread behind an
// in-memory pipe; the handler's response head and body chunks are
// streamed back as they are written, so SSE frames keep their timing
// and a client disconnect reaches the handler as a write error.
// Request bodies are buffered (the handler buffers them too) up to
// [`MAX_TRANSPORT_REQUEST_BODY`]; response bodies are never buffered
// whole.
// ---------------------------------------------------------------------------

/// The existing synchronous HTTP/1.1 handler shape: read one request
/// from the stream, write one response (head, then body/SSE frames,
/// flushing as produced), return. `handle_conn` in the `unified`
/// binary already has exactly this shape.
pub trait ReadWrite: Read + Write + Send {}
impl<T: Read + Write + Send> ReadWrite for T {}

pub type Http11Handler = dyn Fn(&mut dyn ReadWrite) + Send + Sync;

/// Which protocol a served connection actually negotiated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NegotiatedProtocol {
    /// HTTP/2 over TLS (ALPN `h2`).
    Http2,
    /// HTTP/1.1 over TLS (ALPN `http/1.1`, or no ALPN offered).
    Http11,
    /// Cleartext HTTP/2 with prior knowledge (h2c).
    H2c,
}

impl NegotiatedProtocol {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Http2 => "h2",
            Self::Http11 => "http/1.1",
            Self::H2c => "h2c",
        }
    }
}

/// Largest request body the transport buffers before handing it to
/// the handler (the handler enforces its own, usually smaller, limit
/// and answers 413 itself below this cap). Above it the transport
/// answers 413 without invoking the handler.
pub const MAX_TRANSPORT_REQUEST_BODY: usize = 32 * 1024 * 1024;
/// Largest request/response head the transport will parse.
const MAX_TRANSPORT_HEAD: usize = 64 * 1024;
/// Concurrent HTTP/2 streams accepted on one connection.
const MAX_H2_CONCURRENT_STREAMS: u32 = 64;

fn transport_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("HTTP/2 runtime: {e}"))
}

/// Serve one accepted TLS connection: handshake (mTLS included, per
/// `config`), then dispatch on the negotiated ALPN — `h2` speaks
/// HTTP/2 with multiplexed streams, anything else (`http/1.1` or no
/// ALPN) serves one HTTP/1.1 request. Both run `handler` unchanged.
/// Blocking: call it on the connection's own thread, exactly where
/// the accept loop previously called the handler directly. Build
/// `config` with [`server_config_h2_with_mtls`] so `h2` is actually
/// offered; with a legacy config this still works and simply always
/// negotiates HTTP/1.1.
pub fn serve_tls_connection(
    stream: TcpStream,
    config: Arc<ServerConfig>,
    handler: Arc<Http11Handler>,
) -> Result<NegotiatedProtocol, String> {
    let runtime = transport_runtime()?;
    runtime.block_on(async move {
        stream.set_nonblocking(true).map_err(|e| format!("TLS socket: {e}"))?;
        let tcp = tokio::net::TcpStream::from_std(stream)
            .map_err(|e| format!("TLS socket: {e}"))?;
        let acceptor = tokio_rustls::TlsAcceptor::from(config);
        let tls = tokio::time::timeout(Duration::from_secs(15), acceptor.accept(tcp))
            .await
            .map_err(|_| "TLS handshake timed out".to_string())?
            .map_err(|e| format!("TLS handshake: {e}"))?;
        let alpn = tls.get_ref().1.alpn_protocol().map(|p| p.to_vec());
        if alpn.as_deref() == Some(b"h2".as_slice()) {
            serve_h2(tls, handler).await?;
            Ok(NegotiatedProtocol::Http2)
        } else {
            serve_http11(tls, handler).await?;
            Ok(NegotiatedProtocol::Http11)
        }
    })
}

/// Serve one cleartext HTTP/2 (h2c, prior knowledge) connection:
/// `curl --http2-prior-knowledge`. No TLS, no upgrade dance — the
/// client must speak HTTP/2 from the first byte. For local/trusted
/// use; the TLS listener is the authenticated surface.
pub fn serve_h2c_connection(
    stream: TcpStream,
    handler: Arc<Http11Handler>,
) -> Result<NegotiatedProtocol, String> {
    let runtime = transport_runtime()?;
    runtime.block_on(async move {
        stream.set_nonblocking(true).map_err(|e| format!("h2c socket: {e}"))?;
        let tcp = tokio::net::TcpStream::from_std(stream)
            .map_err(|e| format!("h2c socket: {e}"))?;
        serve_h2(tcp, handler).await?;
        Ok(NegotiatedProtocol::H2c)
    })
}

async fn serve_h2<IO>(io: IO, handler: Arc<Http11Handler>) -> Result<(), String>
where
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let mut builder = h2::server::Builder::new();
    builder
        .max_concurrent_streams(MAX_H2_CONCURRENT_STREAMS)
        .initial_window_size(256 * 1024)
        .max_header_list_size(MAX_TRANSPORT_HEAD as u32);
    let mut conn = builder
        .handshake(io)
        .await
        .map_err(|e| format!("HTTP/2 handshake: {e}"))?;
    let mut tasks = tokio::task::JoinSet::new();
    let mut result = Ok(());
    loop {
        match conn.accept().await {
            Some(Ok((request, respond))) => {
                let handler = Arc::clone(&handler);
                tasks.spawn(async move { handle_h2_stream(request, respond, handler).await });
            }
            Some(Err(e)) => {
                // Protocol error / GOAWAY from the peer: the
                // connection is done; in-flight streams are aborted
                // below rather than left writing into a dead socket.
                if !e.is_io() {
                    result = Err(format!("HTTP/2 connection: {e}"));
                }
                break;
            }
            None => break, // client closed the connection cleanly
        }
    }
    // Give in-flight streams a brief chance to finish (normal case:
    // they already have, the client closed after the last response),
    // then abort whatever is left so this thread never hangs.
    let drain = async { while tasks.join_next().await.is_some() {} };
    if tokio::time::timeout(Duration::from_secs(5), drain).await.is_err() {
        tasks.abort_all();
    }
    result
}

/// Headers that must not cross between HTTP/2 and the HTTP/1.1 wire
/// form (connection-specific, or re-derived by the transport).
fn is_hop_by_hop(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "connection" | "keep-alive" | "proxy-connection" | "transfer-encoding"
            | "te" | "trailer" | "upgrade" | "host" | "content-length"
    )
}

/// Serialize one request in the HTTP/1.1 wire form the handler
/// parses. `authority` becomes the `Host` header (the loopback host
/// gate reads it); the body length is always explicit.
fn build_http11_request(
    method: &str,
    target: &str,
    authority: Option<&str>,
    headers: &[(String, Vec<u8>)],
    body: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 512);
    out.extend_from_slice(format!("{method} {target} HTTP/1.1\r\n").as_bytes());
    out.extend_from_slice(
        format!("Host: {}\r\n", authority.unwrap_or("127.0.0.1")).as_bytes(),
    );
    for (name, value) in headers {
        if is_hop_by_hop(name) {
            continue;
        }
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(
        format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes(),
    );
    out.extend_from_slice(body);
    out
}

async fn handle_h2_stream(
    request: http::Request<h2::RecvStream>,
    mut respond: h2::server::SendResponse<bytes::Bytes>,
    handler: Arc<Http11Handler>,
) {
    let (parts, mut body_stream) = request.into_parts();
    let method = parts.method.as_str().to_string();
    let target = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    let authority = parts.uri.authority().map(|a| a.as_str().to_string());
    let headers: Vec<(String, Vec<u8>)> = parts
        .headers
        .iter()
        .map(|(k, v)| (k.as_str().to_string(), v.as_bytes().to_vec()))
        .collect();
    // Buffer the request body (bounded), releasing flow-control
    // capacity as it arrives so large uploads are not window-stalled.
    let mut body = Vec::new();
    let mut too_large = false;
    while let Some(chunk) = body_stream.data().await {
        match chunk {
            Ok(chunk) => {
                let len = chunk.len();
                if body.len() + len > MAX_TRANSPORT_REQUEST_BODY {
                    too_large = true;
                    break;
                }
                body.extend_from_slice(&chunk);
                let _ = body_stream.flow_control().release_capacity(len);
            }
            Err(_) => return, // client reset the stream mid-body
        }
    }
    if too_large {
        send_h2_simple(&mut respond, 413, "request body too large");
        return;
    }
    let request_bytes =
        build_http11_request(&method, &target, authority.as_deref(), &headers, &body);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<DispatchMsg>(32);
    let dispatch_method = method.clone();
    tokio::task::spawn_blocking(move || {
        dispatch_blocking(handler, &dispatch_method, request_bytes, tx)
    });
    // Response head first, then body chunks as the handler writes
    // them (SSE frames keep their timing), honouring flow control.
    let mut send_stream = None;
    while let Some(msg) = rx.recv().await {
        match msg {
            DispatchMsg::Head(status, resp_headers) => {
                let mut builder = http::Response::builder().status(status);
                for (name, value) in &resp_headers {
                    if is_hop_by_hop(name) && !name.eq_ignore_ascii_case("content-length") {
                        continue;
                    }
                    if let Ok(v) = http::HeaderValue::from_bytes(value) {
                        builder = builder.header(name.as_str(), v);
                    }
                }
                match builder.body(()) {
                    Ok(response) => match respond.send_response(response, false) {
                        Ok(stream) => send_stream = Some(stream),
                        Err(_) => return,
                    },
                    Err(_) => return,
                }
            }
            DispatchMsg::Data(data) => {
                let Some(stream) = send_stream.as_mut() else { return };
                let mut rest = bytes::Bytes::from(data);
                while !rest.is_empty() {
                    stream.reserve_capacity(rest.len());
                    let capacity = std::future::poll_fn(|cx| stream.poll_capacity(cx)).await;
                    match capacity {
                        Some(Ok(0)) => continue,
                        Some(Ok(cap)) => {
                            let n = cap.min(rest.len());
                            let piece = rest.split_to(n);
                            if stream.send_data(piece, false).is_err() {
                                return; // client gone; dropping rx
                                        // fails the handler's writes
                            }
                        }
                        _ => return,
                    }
                }
            }
            DispatchMsg::End => break,
        }
    }
    if let Some(mut stream) = send_stream {
        let _ = stream.send_data(bytes::Bytes::new(), true);
    } else {
        send_h2_simple(&mut respond, 502, "gateway handler produced no response");
    }
}

fn send_h2_simple(
    respond: &mut h2::server::SendResponse<bytes::Bytes>,
    status: u16,
    message: &str,
) {
    let body = format!("{{\"error\":{{\"message\":\"{message}\"}}}}");
    let response = http::Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .header("content-length", body.len().to_string())
        .body(())
        .expect("static response");
    if let Ok(mut stream) = respond.send_response(response, false) {
        let _ = stream.send_data(bytes::Bytes::from(body), true);
    }
}

/// One HTTP/1.1 request over an async stream (TLS fallback path):
/// parse head + body (Content-Length or chunked, `Expect:
/// 100-continue` honoured), dispatch to the handler, stream the
/// response back (chunked when the handler streams without a
/// length, e.g. SSE), then close — the same one-request,
/// `Connection: close` contract the handler has always had.
async fn serve_http11<IO>(mut io: IO, handler: Arc<Http11Handler>) -> Result<(), String>
where
    IO: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let read_request = async {
        let mut buf: Vec<u8> = Vec::new();
        let mut tmp = [0u8; 8192];
        let head_end = loop {
            if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                break pos + 4;
            }
            if buf.len() > MAX_TRANSPORT_HEAD {
                return Err((431u16, "request head too large"));
            }
            match io.read(&mut tmp).await {
                Ok(0) => return Err((400, "empty request")),
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(_) => return Err((400, "request read failed")),
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
        let mut lines = head.lines();
        let request_line = lines.next().unwrap_or("");
        let mut it = request_line.split_whitespace();
        let method = it.next().unwrap_or("").to_string();
        let target = it.next().unwrap_or("/").to_string();
        if method.is_empty() {
            return Err((400, "malformed request line"));
        }
        let mut headers: Vec<(String, Vec<u8>)> = Vec::new();
        let mut host: Option<String> = None;
        let mut content_length: Option<usize> = None;
        let mut chunked = false;
        let mut expect_continue = false;
        for line in lines {
            let Some((name, value)) = line.split_once(':') else { continue };
            let (name, value) = (name.trim().to_string(), value.trim().to_string());
            match name.to_ascii_lowercase().as_str() {
                "host" => host = Some(value.clone()),
                "content-length" => content_length = value.parse().ok(),
                "transfer-encoding" => {
                    chunked = value.to_ascii_lowercase().contains("chunked")
                }
                "expect" => {
                    expect_continue = value.eq_ignore_ascii_case("100-continue")
                }
                _ => {}
            }
            headers.push((name, value.into_bytes()));
            if headers.len() > 200 {
                return Err((431, "too many headers"));
            }
        }
        if expect_continue {
            let _ = io.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await;
            let _ = io.flush().await;
        }
        let mut rest: Vec<u8> = buf.split_off(head_end);
        let body = if chunked {
            let mut decoded = Vec::new();
            loop {
                // Decode one chunk at a time from `rest`, refilling
                // from the socket as needed.
                let line_end = loop {
                    if let Some(pos) = find_subslice(&rest, b"\r\n") {
                        break pos;
                    }
                    match io.read(&mut tmp).await {
                        Ok(0) => return Err((400, "truncated chunked body")),
                        Ok(n) => rest.extend_from_slice(&tmp[..n]),
                        Err(_) => return Err((400, "request read failed")),
                    }
                };
                let size_str = String::from_utf8_lossy(&rest[..line_end]).into_owned();
                let size = usize::from_str_radix(
                    size_str.split(';').next().unwrap_or("").trim(), 16,
                )
                .map_err(|_| (400u16, "bad chunk size"))?;
                rest.drain(..line_end + 2);
                if size == 0 {
                    break;
                }
                if decoded.len() + size > MAX_TRANSPORT_REQUEST_BODY {
                    return Err((413, "request body too large"));
                }
                while rest.len() < size + 2 {
                    match io.read(&mut tmp).await {
                        Ok(0) => return Err((400, "truncated chunked body")),
                        Ok(n) => rest.extend_from_slice(&tmp[..n]),
                        Err(_) => return Err((400, "request read failed")),
                    }
                }
                decoded.extend_from_slice(&rest[..size]);
                rest.drain(..size + 2);
            }
            decoded
        } else {
            let want = content_length.unwrap_or(0);
            if want > MAX_TRANSPORT_REQUEST_BODY {
                return Err((413, "request body too large"));
            }
            while rest.len() < want {
                match io.read(&mut tmp).await {
                    Ok(0) => break,
                    Ok(n) => rest.extend_from_slice(&tmp[..n]),
                    Err(_) => return Err((400, "request read failed")),
                }
            }
            rest.truncate(want);
            rest
        };
        Ok::<_, (u16, &'static str)>((method, target, host, headers, body))
    };
    let (method, target, host, headers, body) =
        match tokio::time::timeout(Duration::from_secs(120), read_request).await {
            Ok(Ok(parts)) => parts,
            Ok(Err((status, message))) => {
                let body = format!("{{\"error\":{{\"message\":\"{message}\"}}}}");
                let _ = io
                    .write_all(format!(
                        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        reason_phrase(status),
                        body.len()
                    ).as_bytes())
                    .await;
                let _ = io.flush().await;
                return Ok(());
            }
            Err(_) => return Ok(()), // read timeout: just close
        };
    let request_bytes =
        build_http11_request(&method, &target, host.as_deref(), &headers, &body);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<DispatchMsg>(32);
    let dispatch_method = method.clone();
    tokio::task::spawn_blocking(move || {
        dispatch_blocking(handler, &dispatch_method, request_bytes, tx)
    });
    let mut chunked_response = false;
    let mut head_sent = false;
    while let Some(msg) = rx.recv().await {
        match msg {
            DispatchMsg::Head(status, resp_headers) => {
                head_sent = true;
                let has_length = resp_headers
                    .iter()
                    .any(|(n, _)| n.eq_ignore_ascii_case("content-length"));
                chunked_response = !has_length;
                let mut head = format!("HTTP/1.1 {status} {}\r\n", reason_phrase(status));
                for (name, value) in &resp_headers {
                    if is_hop_by_hop(name)
                        && !name.eq_ignore_ascii_case("content-length")
                    {
                        continue;
                    }
                    head.push_str(name);
                    head.push_str(": ");
                    head.push_str(&String::from_utf8_lossy(value));
                    head.push_str("\r\n");
                }
                if chunked_response {
                    head.push_str("Transfer-Encoding: chunked\r\n");
                }
                head.push_str("Connection: close\r\n\r\n");
                if io.write_all(head.as_bytes()).await.is_err() {
                    return Ok(());
                }
                let _ = io.flush().await;
            }
            DispatchMsg::Data(data) => {
                let written = if chunked_response {
                    let mut frame = format!("{:x}\r\n", data.len()).into_bytes();
                    frame.extend_from_slice(&data);
                    frame.extend_from_slice(b"\r\n");
                    io.write_all(&frame).await
                } else {
                    io.write_all(&data).await
                };
                if written.is_err() {
                    return Ok(()); // client gone; rx drop cancels handler
                }
                let _ = io.flush().await;
            }
            DispatchMsg::End => break,
        }
    }
    if !head_sent {
        let body = "{\"error\":{\"message\":\"gateway handler produced no response\"}}";
        let _ = io
            .write_all(format!(
                "HTTP/1.1 502 Bad Gateway\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ).as_bytes())
            .await;
    } else if chunked_response {
        let _ = io.write_all(b"0\r\n\r\n").await;
    }
    let _ = io.flush().await;
    let _ = io.shutdown().await;
    Ok(())
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        529 => "Overloaded",
        _ => "Error",
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Messages from the blocking handler dispatch to the async
/// transport: one head, then body chunks as written, then end.
enum DispatchMsg {
    Head(u16, Vec<(String, Vec<u8>)>),
    Data(Vec<u8>),
    End,
}

/// In-memory blocking pipe end: `Read` pulls what the peer wrote,
/// `Write` pushes to the peer. Bounded, so a fast handler writing
/// to a slow client feels backpressure instead of buffering whole
/// streams in memory; a dropped peer turns writes into
/// `BrokenPipe` (the handler's client-disconnect signal).
struct PipeStream {
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
    tx: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
}

fn pipe_pair() -> (PipeStream, PipeStream) {
    let (tx_a, rx_b) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
    let (tx_b, rx_a) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
    (
        PipeStream { rx: rx_a, buf: Vec::new(), pos: 0, tx: Some(tx_a) },
        PipeStream { rx: rx_b, buf: Vec::new(), pos: 0, tx: Some(tx_b) },
    )
}

impl Read for PipeStream {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.buf.len() {
            match self.rx.recv() {
                Ok(chunk) => {
                    self.buf = chunk;
                    self.pos = 0;
                    if self.buf.is_empty() {
                        return Ok(0);
                    }
                }
                Err(_) => return Ok(0), // peer closed: EOF
            }
        }
        let n = (self.buf.len() - self.pos).min(out.len());
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl Write for PipeStream {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let Some(tx) = &self.tx else {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe closed"));
        };
        // Split so one huge write cannot monopolise the channel.
        for piece in data.chunks(16 * 1024) {
            tx.send(piece.to_vec()).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "peer closed")
            })?;
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Run `handler` on a blocking thread with `request_bytes` as its
/// HTTP/1.1 request, forwarding its response head and body chunks
/// to `tx` as they are written. Response framing is decoded
/// (Content-Length / chunked / close-delimited) so the transport
/// can re-frame it for HTTP/2 or HTTP/1.1. If the receiver goes
/// away (client disconnect) the pipe is dropped, the handler's
/// next write fails, and its streaming path cancels upstream.
fn dispatch_blocking(
    handler: Arc<Http11Handler>,
    method: &str,
    request_bytes: Vec<u8>,
    tx: tokio::sync::mpsc::Sender<DispatchMsg>,
) {
    let (mut mine, mut theirs) = pipe_pair();
    let handler_thread = std::thread::spawn(move || {
        handler(&mut theirs);
        // `theirs` drops here: response EOF for the reader below.
    });
    // Feed the request, then half-close so a handler reading to EOF
    // also terminates. (It normally reads exactly Content-Length.)
    let _ = mine.write_all(&request_bytes);
    mine.tx = None;
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 16 * 1024];
    let mut head_sent = false;
    let mut framing = Framing::Eof;
    let mut chunk_state = ChunkState::Size;
    loop {
        // Forward everything decodable already buffered.
        if head_sent {
            match forward_body(&mut buf, &mut framing, &mut chunk_state, &tx) {
                Forward::Done => {
                    let _ = tx.blocking_send(DispatchMsg::End);
                    return;
                }
                Forward::ClientGone => return,
                Forward::NeedMore => {}
            }
        } else if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            let head_bytes: Vec<u8> = buf.drain(..pos + 4).collect();
            let Some((status, headers)) = parse_response_head(&head_bytes) else {
                let _ = tx.blocking_send(DispatchMsg::End);
                return;
            };
            if (100..200).contains(&status) && status != 101 {
                continue; // interim head; the final one follows
            }
            framing = response_framing(method, status, &headers);
            if tx.blocking_send(DispatchMsg::Head(status, headers)).is_err() {
                return;
            }
            head_sent = true;
            if matches!(framing, Framing::NoBody) {
                let _ = tx.blocking_send(DispatchMsg::End);
                return;
            }
            continue;
        } else if buf.len() > MAX_TRANSPORT_HEAD {
            let _ = tx.blocking_send(DispatchMsg::End);
            return;
        }
        match mine.read(&mut tmp) {
            Ok(0) => break, // handler finished / closed
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    // EOF: flush whatever body remains decodable, then end. With no
    // head at all the transport answers 502 (head_sent stays false
    // and only End is sent).
    if head_sent {
        let _ = forward_body(&mut buf, &mut framing, &mut chunk_state, &tx);
        if matches!(framing, Framing::Eof) && !buf.is_empty() {
            let _ = tx.blocking_send(DispatchMsg::Data(std::mem::take(&mut buf)));
        }
    }
    let _ = tx.blocking_send(DispatchMsg::End);
    drop(mine);
    let _ = handler_thread.join();
}

#[derive(Clone, Copy, PartialEq)]
enum Framing {
    Length(usize),
    Chunked,
    Eof,
    NoBody,
}

#[derive(Clone, Copy, PartialEq)]
enum ChunkState {
    Size,
    Data(usize),
    Trailer,
    Done,
}

enum Forward {
    Done,
    NeedMore,
    ClientGone,
}

fn parse_response_head(head: &[u8]) -> Option<(u16, Vec<(String, Vec<u8>)>)> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.lines();
    let status: u16 = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            if !name.is_empty() {
                headers.push((name.to_string(), value.trim().as_bytes().to_vec()));
            }
        }
    }
    Some((status, headers))
}

fn response_framing(method: &str, status: u16, headers: &[(String, Vec<u8>)]) -> Framing {
    if method.eq_ignore_ascii_case("HEAD") || matches!(status, 204 | 304) {
        return Framing::NoBody;
    }
    let mut length = None;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("transfer-encoding")
            && String::from_utf8_lossy(value).to_ascii_lowercase().contains("chunked")
        {
            return Framing::Chunked;
        }
        if name.eq_ignore_ascii_case("content-length") {
            length = String::from_utf8_lossy(value).trim().parse::<usize>().ok();
        }
    }
    match length {
        Some(n) => Framing::Length(n),
        None => Framing::Eof,
    }
}

/// Decode and forward as much buffered body as possible.
fn forward_body(
    buf: &mut Vec<u8>,
    framing: &mut Framing,
    chunk_state: &mut ChunkState,
    tx: &tokio::sync::mpsc::Sender<DispatchMsg>,
) -> Forward {
    match framing {
        Framing::NoBody => Forward::Done,
        Framing::Eof => {
            if buf.is_empty() {
                Forward::NeedMore
            } else {
                let data = std::mem::take(buf);
                if tx.blocking_send(DispatchMsg::Data(data)).is_err() {
                    Forward::ClientGone
                } else {
                    Forward::NeedMore
                }
            }
        }
        Framing::Length(remaining) => {
            if *remaining == 0 {
                return Forward::Done;
            }
            if buf.is_empty() {
                return Forward::NeedMore;
            }
            let n = (*remaining).min(buf.len());
            let data: Vec<u8> = buf.drain(..n).collect();
            *remaining -= n;
            if tx.blocking_send(DispatchMsg::Data(data)).is_err() {
                return Forward::ClientGone;
            }
            if *remaining == 0 {
                Forward::Done
            } else {
                Forward::NeedMore
            }
        }
        Framing::Chunked => loop {
            match *chunk_state {
                ChunkState::Size => {
                    let Some(pos) = find_subslice(buf, b"\r\n") else {
                        return Forward::NeedMore;
                    };
                    let line: Vec<u8> = buf.drain(..pos + 2).collect();
                    let text = String::from_utf8_lossy(&line);
                    let size = usize::from_str_radix(
                        text.split(';').next().unwrap_or("").trim(), 16,
                    )
                    .unwrap_or(0);
                    *chunk_state = if size == 0 {
                        ChunkState::Trailer
                    } else {
                        ChunkState::Data(size)
                    };
                }
                ChunkState::Data(remaining) => {
                    if buf.is_empty() {
                        return Forward::NeedMore;
                    }
                    // Hold back a possible split "\r\n" after the
                    // chunk data unless the whole chunk is present.
                    let n = remaining.min(buf.len());
                    let data: Vec<u8> = buf.drain(..n).collect();
                    if tx.blocking_send(DispatchMsg::Data(data)).is_err() {
                        return Forward::ClientGone;
                    }
                    let left = remaining - n;
                    *chunk_state = if left == 0 {
                        // Consume the trailing CRLF when it arrives.
                        ChunkState::Data(0)
                    } else {
                        ChunkState::Data(left)
                    };
                    if left == 0 {
                        if buf.len() >= 2 {
                            buf.drain(..2);
                            *chunk_state = ChunkState::Size;
                        } else {
                            return Forward::NeedMore;
                        }
                    }
                }
                ChunkState::Trailer => {
                    // Terminal chunk seen; trailers (if any) end at
                    // a blank line, but the body is complete either
                    // way — do not wait for the handler to close.
                    *chunk_state = ChunkState::Done;
                    return Forward::Done;
                }
                ChunkState::Done => return Forward::Done,
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn hosts() -> Vec<String> {
        vec!["localhost".into(), "127.0.0.1".into()]
    }

    #[test]
    fn malformed_multibyte_head_errors_instead_of_panicking() {
        // Regression: the error preview sliced the head at byte 120,
        // inside a multibyte character of a hostile/broken upstream
        // response, panicking instead of returning the error.
        let raw = format!("{} rest\r\n\r\n", "\u{62e}".repeat(100));
        let err = parse_http_response_bytes(raw.as_bytes()).unwrap_err();
        assert!(err.contains("malformed HTTP response"), "{err}");
    }

    /// Spawn a one-shot TLS server that replies with a fixed JSON body.
    fn spawn_tls_server(config: Arc<ServerConfig>) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((sock, _)) = listener.accept() {
                if let Ok(mut stream) = accept_tls(sock, config) {
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf);
                    let body = r#"{"ok":true,"via":"https"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nRetry-After: 9\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    stream.conn.send_close_notify();
                    let _ = stream.conn.complete_io(&mut stream.sock);
                }
            }
        });
        port
    }

    #[test]
    fn self_signed_generation_parses() {
        let (cert_pem, key_pem) = generate_self_signed(&hosts()).unwrap();
        assert!(cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(key_pem.contains("PRIVATE KEY"));
        let (certs, _key) = load_pem_material(&cert_pem, &key_pem).unwrap();
        assert_eq!(certs.len(), 1);
        assert!(generate_self_signed(&[]).is_err());
        assert!(load_pem_material("nope", &key_pem).is_err());
        assert!(load_pem_material(&cert_pem, "nope").is_err());
    }

    #[test]
    fn server_config_modes_and_errors() {
        // Enabled with nothing configured: loud error, no silent HTTP fallback.
        let mut tls = TlsConfig { enabled: true, ..Default::default() };
        assert!(server_config(&tls).unwrap_err().contains("no certificate configured"));
        // One-sided pair.
        tls.cert_path = Some("cert.pem".into());
        assert!(server_config(&tls).unwrap_err().contains("must be set together"));
        // Missing files.
        tls.key_path = Some("key.pem".into());
        tls.cert_path = Some("/nonexistent/unified-cert.pem".into());
        assert!(server_config(&tls).unwrap_err().contains("cert_path"));
        // Self-signed mode.
        let tls = TlsConfig { enabled: true, self_signed: true, ..Default::default() };
        let (_cfg, source) = server_config(&tls).unwrap();
        assert!(matches!(source, TlsSource::SelfSigned { .. }));
    }

    #[test]
    fn server_config_from_real_files() {
        let bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let dir = std::env::temp_dir().join(format!("unified-tls-test-{}-{}", std::process::id(), unified_core::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let cert_path = dir.join("cert.pem");
        let key_path = dir.join("key.pem");
        std::fs::write(&cert_path, &bundle.cert_pem).unwrap();
        std::fs::write(&key_path, &bundle.key_pem).unwrap();
        let tls = TlsConfig {
            enabled: true,
            cert_path: Some(cert_path.to_string_lossy().into()),
            key_path: Some(key_path.to_string_lossy().into()),
            ..Default::default()
        };
        let (_cfg, source) = server_config(&tls).unwrap();
        assert!(matches!(source, TlsSource::Files { .. }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn https_url_parsing() {
        assert_eq!(
            parse_https_url("https://api.example.com/v1/chat").unwrap(),
            ("api.example.com".into(), 443, "/v1/chat".into())
        );
        assert_eq!(
            parse_https_url("https://127.0.0.1:8788/health").unwrap(),
            ("127.0.0.1".into(), 8788, "/health".into())
        );
        assert_eq!(
            parse_https_url("https://[::1]:8443").unwrap(),
            ("::1".into(), 8443, "/".into())
        );
        assert!(parse_https_url("http://example.com").is_err());
        assert!(parse_https_url("https://user:pass@example.com").is_err());
        // Bracketed hosts must be real IPv6 addresses, not hex/colon
        // soup that only fails later at connect/SNI time.
        for bad in [
            "https://[12345::]/", "https://[1::2::3]/",
            "https://[::ffff:999.1.1.1]/", "https://[:::]/",
        ] {
            assert!(parse_https_url(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_https_url("https://[::ffff:127.0.0.1]/").unwrap().0,
            "::ffff:127.0.0.1"
        );
    }

    #[test]
    fn https_loopback_verified_with_local_ca() {
        let bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let config = server_config_from_pem(&bundle.cert_pem, &bundle.key_pem).unwrap();
        let port = spawn_tls_server(config);
        let resp = https_request_with_headers(
            "GET",
            &format!("https://127.0.0.1:{port}/health"),
            &[],
            None,
            Duration::from_secs(5),
            Some(&bundle.ca_cert_pem),
        )
        .unwrap();
        assert_eq!(resp.status, 200);
        assert!(resp.body.contains("\"via\":\"https\""), "{}", resp.body);
        assert_eq!(resp.header("retry-after"), Some("9"));
        assert_eq!(resp.retry_after_secs(), Some(9));
        assert_eq!(resp.content_type(), Some("application/json"));
        assert!(!resp.is_sse());
    }

    #[test]
    fn https_loopback_rejects_untrusted_ca() {
        // Server uses one CA; client trusts a different CA: must fail.
        let server_bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let other_bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let config =
            server_config_from_pem(&server_bundle.cert_pem, &server_bundle.key_pem).unwrap();
        let port = spawn_tls_server(config);
        let err = https_request(
            "GET",
            &format!("https://127.0.0.1:{port}/health"),
            &[],
            None,
            Duration::from_secs(5),
            Some(&other_bundle.ca_cert_pem),
        )
        .unwrap_err();
        assert!(!err.is_empty());
    }

    #[test]
    fn https_loopback_self_signed_as_trust_anchor() {
        let (cert_pem, key_pem) = generate_self_signed(&hosts()).unwrap();
        let config = server_config_from_pem(&cert_pem, &key_pem).unwrap();
        let port = spawn_tls_server(config);
        let (status, _) = https_request(
            "GET",
            &format!("https://localhost:{port}/health"),
            &[],
            None,
            Duration::from_secs(5),
            Some(&cert_pem),
        )
        .unwrap();
        assert_eq!(status, 200);
    }
    fn mtls_get(
        port: u16,
        ca_pem: &str,
        client_cert: Option<(&str, &str)>,
    ) -> Result<HttpResponse, String> {
        https_request_with_client_auth(
            "GET",
            &format!("https://127.0.0.1:{port}/health"),
            &[],
            None,
            Duration::from_secs(5),
            Some(ca_pem),
            client_cert,
        )
    }

    #[test]
    fn mtls_required_accepts_valid_client_cert() {
        let bundle = generate_mtls_bundle(&hosts(), "ali-laptop").unwrap();
        let config = server_config_from_pem_with_mtls(
            &bundle.cert_pem,
            &bundle.key_pem,
            Some(&bundle.ca_cert_pem),
            true,
        )
        .unwrap();
        let port = spawn_tls_server(config);
        let resp = mtls_get(
            port,
            &bundle.ca_cert_pem,
            Some((&bundle.client_cert_pem, &bundle.client_key_pem)),
        )
        .unwrap();
        assert_eq!(resp.status, 200);
    }

    #[test]
    fn mtls_required_rejects_no_client_cert() {
        let bundle = generate_mtls_bundle(&hosts(), "ali-laptop").unwrap();
        let config = server_config_from_pem_with_mtls(
            &bundle.cert_pem,
            &bundle.key_pem,
            Some(&bundle.ca_cert_pem),
            true,
        )
        .unwrap();
        let port = spawn_tls_server(config);
        assert!(mtls_get(port, &bundle.ca_cert_pem, None).is_err());
    }

    #[test]
    fn mtls_required_rejects_foreign_ca_client_cert() {
        let bundle = generate_mtls_bundle(&hosts(), "ali-laptop").unwrap();
        let foreign = generate_mtls_bundle(&hosts(), "stranger").unwrap();
        let config = server_config_from_pem_with_mtls(
            &bundle.cert_pem,
            &bundle.key_pem,
            Some(&bundle.ca_cert_pem),
            true,
        )
        .unwrap();
        let port = spawn_tls_server(config);
        assert!(mtls_get(
            port,
            &bundle.ca_cert_pem,
            Some((&foreign.client_cert_pem, &foreign.client_key_pem)),
        )
        .is_err());
    }

    #[test]
    fn mtls_optional_allows_anonymous_but_rejects_invalid_cert() {
        let bundle = generate_mtls_bundle(&hosts(), "ali-laptop").unwrap();
        let foreign = generate_mtls_bundle(&hosts(), "stranger").unwrap();
        let mk = || {
            server_config_from_pem_with_mtls(
                &bundle.cert_pem,
                &bundle.key_pem,
                Some(&bundle.ca_cert_pem),
                false,
            )
            .unwrap()
        };
        // No certificate: allowed through.
        let port = spawn_tls_server(mk());
        assert_eq!(mtls_get(port, &bundle.ca_cert_pem, None).unwrap().status, 200);
        // Valid certificate: allowed.
        let port = spawn_tls_server(mk());
        assert_eq!(
            mtls_get(
                port,
                &bundle.ca_cert_pem,
                Some((&bundle.client_cert_pem, &bundle.client_key_pem)),
            )
            .unwrap()
            .status,
            200
        );
        // Presented but untrusted certificate: rejected, not downgraded.
        let port = spawn_tls_server(mk());
        assert!(mtls_get(
            port,
            &bundle.ca_cert_pem,
            Some((&foreign.client_cert_pem, &foreign.client_key_pem)),
        )
        .is_err());
    }

    #[test]
    fn mtls_config_errors_fail_loud() {
        let bundle = generate_mtls_bundle(&hosts(), "ali-laptop").unwrap();
        // require without a CA: error, never silent no-auth.
        let err = server_config_from_pem_with_mtls(
            &bundle.cert_pem, &bundle.key_pem, None, true,
        )
        .unwrap_err();
        assert!(err.contains("require_client_cert"), "{err}");
        // CA PEM with no certificate block.
        assert!(server_config_from_pem_with_mtls(
            &bundle.cert_pem, &bundle.key_pem, Some("not a pem"), true,
        )
        .is_err());
        // Default MtlsConfig is off.
        assert!(!MtlsConfig::default().is_enabled());
        // server_config_with_mtls: missing client CA file fails loudly.
        let tls = TlsConfig { enabled: true, self_signed: true, ..Default::default() };
        let mtls = MtlsConfig {
            client_ca_path: Some("/nonexistent/unified-client-ca.pem".into()),
            require_client_cert: true,
        };
        assert!(server_config_with_mtls(&tls, &mtls)
            .unwrap_err()
            .contains("client_ca_path"));
        // require_client_cert without a path, via the config entry point.
        let mtls = MtlsConfig { client_ca_path: None, require_client_cert: true };
        assert!(server_config_with_mtls(&tls, &mtls).is_err());
        // Empty client name rejected at generation time.
        assert!(generate_mtls_bundle(&hosts(), "  ").is_err());
    }

    #[test]
    fn mtls_via_config_files_end_to_end() {
        // The exact coordinator wiring path: cert/key files in TlsConfig,
        // client CA file in MtlsConfig.
        let bundle = generate_mtls_bundle(&hosts(), "ali-laptop").unwrap();
        let dir = std::env::temp_dir().join(format!(
            "unified-mtls-test-{}-{}",
            std::process::id(),
            unified_core::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, pem: &str| {
            let path = dir.join(name);
            std::fs::write(&path, pem).unwrap();
            path.to_string_lossy().into_owned()
        };
        let tls = TlsConfig {
            enabled: true,
            cert_path: Some(write("cert.pem", &bundle.cert_pem)),
            key_path: Some(write("key.pem", &bundle.key_pem)),
            ..Default::default()
        };
        let mtls = MtlsConfig {
            client_ca_path: Some(write("client-ca.pem", &bundle.ca_cert_pem)),
            require_client_cert: true,
        };
        assert!(mtls.is_enabled());
        let (config, _source) = server_config_with_mtls(&tls, &mtls).unwrap();
        let port = spawn_tls_server(config);
        assert_eq!(
            mtls_get(
                port,
                &bundle.ca_cert_pem,
                Some((&bundle.client_cert_pem, &bundle.client_key_pem)),
            )
            .unwrap()
            .status,
            200
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn alpn_advertises_http11_only() {
        // Legacy configs (and the outbound client) stay HTTP/1.1-only;
        // only the h2 configs paired with serve_tls_connection offer `h2`.
        assert_eq!(ALPN_PROTOCOLS, &[b"http/1.1".as_slice()]);
        let bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let server = server_config_from_pem(&bundle.cert_pem, &bundle.key_pem).unwrap();
        assert_eq!(server.alpn_protocols, vec![b"http/1.1".to_vec()]);
        let client = client_config(Some(&bundle.ca_cert_pem)).unwrap();
        assert_eq!(client.alpn_protocols, vec![b"http/1.1".to_vec()]);
    }

    // -- HTTP/2 transport (wave 9) ------------------------------------

    /// Handler with the exact shape of the unified binary's
    /// `handle_conn`: parse one HTTP/1.1 request, write one response;
    /// `/stream` writes SSE frames incrementally without a length.
    fn h2_test_handler() -> Arc<Http11Handler> {
        Arc::new(|stream: &mut dyn ReadWrite| {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let (head_end, content_len) = loop {
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).into_owned();
                    let len = head
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:")
                            .map(|v| v.trim().parse().unwrap_or(0)))
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + len {
                        break (pos + 4, len);
                    }
                }
                match stream.read(&mut tmp) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                }
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
            let body = String::from_utf8_lossy(&buf[head_end..head_end + content_len])
                .into_owned();
            let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
            let host = head
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("host:")
                    .map(|v| v.trim().to_string()))
                .unwrap_or_default();
            if path == "/stream" {
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                      Connection: close\r\n\r\n",
                );
                let _ = stream.flush();
                for i in 1..=3 {
                    let _ = stream.write_all(
                        format!("data: {{\"n\":{i}}}\n\n").as_bytes(),
                    );
                    let _ = stream.flush();
                    std::thread::sleep(Duration::from_millis(15));
                }
                let _ = stream.write_all(b"data: [DONE]\n\n");
                let _ = stream.flush();
            } else {
                let payload = format!(
                    "{{\"ok\":true,\"path\":\"{path}\",\"host\":\"{host}\",\"echo\":{}}}",
                    if body.is_empty() { "null".to_string() } else { body }
                );
                let _ = stream.write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                    payload.len()
                ).as_bytes());
                let _ = stream.flush();
            }
        })
    }

    fn spawn_h2_tls_server() -> (u16, String) {
        let bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let config =
            server_config_from_pem_h2(&bundle.cert_pem, &bundle.key_pem).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler = h2_test_handler();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let config = Arc::clone(&config);
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let _ = serve_tls_connection(stream, config, handler);
                });
            }
        });
        (port, bundle.ca_cert_pem)
    }

    async fn h2_tls_client(
        port: u16,
        ca_pem: &str,
    ) -> (h2::client::SendRequest<bytes::Bytes>, String) {
        let roots = root_store_from_pem(ca_pem, "test").unwrap();
        let mut config = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let name = ServerName::try_from("localhost").unwrap();
        let tls = connector.connect(name, tcp).await.unwrap();
        let alpn = String::from_utf8_lossy(
            tls.get_ref().1.alpn_protocol().unwrap_or(b""),
        )
        .into_owned();
        let (send_request, connection) = h2::client::handshake(tls).await.unwrap();
        tokio::spawn(async move {
            let _ = connection.await;
        });
        (send_request, alpn)
    }

    async fn h2_roundtrip(
        send_request: &mut h2::client::SendRequest<bytes::Bytes>,
        method: &str,
        uri: &str,
        body: Option<&str>,
    ) -> (u16, String, usize) {
        let ready = send_request.clone();
        let mut ready = ready.ready().await.unwrap();
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json")
            .body(())
            .unwrap();
        let (response, mut send_stream) =
            ready.send_request(request, body.is_none()).unwrap();
        if let Some(body) = body {
            send_stream
                .send_data(bytes::Bytes::from(body.to_string()), true)
                .unwrap();
        }
        let response = response.await.unwrap();
        let status = response.status().as_u16();
        let mut stream = response.into_body();
        let mut text = String::new();
        let mut frames = 0usize;
        while let Some(chunk) = stream.data().await {
            let chunk = chunk.unwrap();
            frames += 1;
            text.push_str(&String::from_utf8_lossy(&chunk));
            let _ = stream.flow_control().release_capacity(chunk.len());
        }
        (status, text, frames)
    }

    #[test]
    fn alpn_h2_config_advertises_h2_then_http11() {
        assert_eq!(ALPN_PROTOCOLS_H2, &[b"h2".as_slice(), b"http/1.1".as_slice()]);
        let bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let server = server_config_from_pem_h2(&bundle.cert_pem, &bundle.key_pem).unwrap();
        assert_eq!(
            server.alpn_protocols,
            vec![b"h2".to_vec(), b"http/1.1".to_vec()]
        );
        // mTLS + h2 compose.
        let mtls = generate_mtls_bundle(&hosts(), "ali-laptop").unwrap();
        let server = server_config_from_pem_h2_with_mtls(
            &mtls.cert_pem, &mtls.key_pem, Some(&mtls.ca_cert_pem), true,
        )
        .unwrap();
        assert_eq!(server.alpn_protocols[0], b"h2".to_vec());
        // Config-file entry point too.
        let tls = TlsConfig { enabled: true, self_signed: true, ..Default::default() };
        let (server, _source) =
            server_config_h2_with_mtls(&tls, &MtlsConfig::default()).unwrap();
        assert_eq!(server.alpn_protocols[0], b"h2".to_vec());
    }

    #[test]
    fn h2_over_tls_echo_streaming_and_multiplex() {
        let (port, ca) = spawn_h2_tls_server();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (mut send_request, alpn) = h2_tls_client(port, &ca).await;
            assert_eq!(alpn, "h2", "ALPN must negotiate h2");
            // POST with body: handler sees path, Host (from
            // :authority) and the exact JSON body.
            let (status, text, _) = h2_roundtrip(
                &mut send_request,
                "POST",
                "https://localhost/echo",
                Some(r#"{"model":"echo","n":1}"#),
            )
            .await;
            assert_eq!(status, 200);
            assert!(text.contains("\"path\":\"/echo\""), "{text}");
            assert!(text.contains("\"host\":\"localhost\""), "{text}");
            assert!(text.contains("\"model\":\"echo\""), "{text}");
            // Streaming: SSE frames arrive incrementally, intact.
            let (status, text, frames) = h2_roundtrip(
                &mut send_request,
                "GET",
                "https://localhost/stream",
                None,
            )
            .await;
            assert_eq!(status, 200);
            assert!(frames >= 2, "expected incremental DATA frames, got {frames}");
            for i in 1..=3 {
                assert!(text.contains(&format!("{{\"n\":{i}}}")), "{text}");
            }
            assert!(text.contains("[DONE]"), "{text}");
            // Multiplexing: two streams in flight on one connection.
            let mut sr_a = send_request.clone();
            let mut sr_b = send_request.clone();
            let task_a = tokio::spawn(async move {
                h2_roundtrip(&mut sr_a, "GET", "https://localhost/a", None).await
            });
            let task_b = tokio::spawn(async move {
                h2_roundtrip(&mut sr_b, "GET", "https://localhost/b", None).await
            });
            let a = task_a.await.unwrap();
            let b = task_b.await.unwrap();
            assert_eq!(a.0, 200);
            assert_eq!(b.0, 200);
            assert!(a.1.contains("\"path\":\"/a\""), "{}", a.1);
            assert!(b.1.contains("\"path\":\"/b\""), "{}", b.1);
        });
    }

    #[test]
    fn http11_fallback_on_h2_listener_and_streaming() {
        // Same h2-config listener, HTTP/1.1-only client (the existing
        // outbound client advertises exactly http/1.1): must still
        // work, buffered and streaming (chunked) alike.
        let (port, ca) = spawn_h2_tls_server();
        let resp = https_request_with_headers(
            "POST",
            &format!("https://localhost:{port}/echo"),
            &[("Content-Type".into(), "application/json".into())],
            Some(r#"{"model":"echo"}"#),
            Duration::from_secs(5),
            Some(&ca),
        )
        .unwrap();
        assert_eq!(resp.status, 200);
        assert!(resp.body.contains("\"path\":\"/echo\""), "{}", resp.body);
        let resp = https_request_with_headers(
            "GET",
            &format!("https://localhost:{port}/stream"),
            &[],
            None,
            Duration::from_secs(5),
            Some(&ca),
        )
        .unwrap();
        assert_eq!(resp.status, 200);
        assert!(resp.is_sse());
        assert!(resp.body.contains("[DONE]"), "{}", resp.body);
    }

    #[test]
    fn h2c_prior_knowledge_cleartext() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler = h2_test_handler();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let _ = serve_h2c_connection(stream, handler);
                });
            }
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let (mut send_request, connection) = h2::client::handshake(tcp).await.unwrap();
            tokio::spawn(async move {
                let _ = connection.await;
            });
            let (status, text, _) = h2_roundtrip(
                &mut send_request,
                "POST",
                "http://127.0.0.1/echo",
                Some(r#"{"via":"h2c"}"#),
            )
            .await;
            assert_eq!(status, 200);
            assert!(text.contains("\"via\":\"h2c\""), "{text}");
        });
    }

    #[test]
    fn retry_after_parsing_forms() {
        assert_eq!(parse_retry_after_ms("37", 0), Some(37_000));
        assert_eq!(parse_retry_after_ms(" 1.5 ", 0), Some(1_500));
        assert_eq!(parse_retry_after_ms("0", 0), Some(0));
        assert_eq!(parse_retry_after_ms("-5", 0), None);
        assert_eq!(parse_retry_after_ms("soon", 0), None);
        // Absurd values clamp instead of overflowing.
        assert_eq!(parse_retry_after_ms("999999999999", 0), Some(MAX_RETRY_AFTER_MS));
        // HTTP-date: 2015-10-21T07:28:00Z == 1445412480.
        assert_eq!(
            parse_retry_after_ms("Wed, 21 Oct 2015 07:28:00 GMT", 1_445_412_440),
            Some(40_000)
        );
        // Past date: retry now.
        assert_eq!(
            parse_retry_after_ms("Wed, 21 Oct 2015 07:28:00 GMT", 1_445_412_480 + 60),
            Some(0)
        );
        // retry-after-ms variant.
        let resp = HttpResponse::new(
            429,
            vec![("retry-after-ms".into(), "2500".into())],
            String::new(),
        );
        assert_eq!(resp.retry_after_ms(), Some(2500));
        assert_eq!(resp.retry_after_secs(), Some(3));
    }

    /// One-shot plain-HTTP server replying with `raw` verbatim.
    fn spawn_http_server(raw: String) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                let _ = sock.write_all(raw.as_bytes());
            }
        });
        port
    }

    #[test]
    fn http_response_headers_and_retry_after_returned() {
        let body = r#"{"error":{"message":"slow down"}}"#;
        let port = spawn_http_server(format!(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 37\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ));
        let resp = http_or_https_request_with_headers(
            "POST", &format!("http://127.0.0.1:{port}/v1/chat/completions"),
            &[("Content-Type".into(), "application/json".into())],
            Some("{}"), Duration::from_secs(5), None,
        ).unwrap();
        assert_eq!(resp.status, 429);
        assert_eq!(resp.body, body);
        assert_eq!(resp.header("Retry-After"), Some("37"));
        assert_eq!(resp.retry_after_ms(), Some(37_000));
        assert_eq!(resp.retry_after_secs(), Some(37));
        assert!(!resp.is_sse());
    }

    #[test]
    fn http_sse_content_type_and_chunked_body() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DONE]\n\n";
        let port = spawn_http_server(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{sse}\r\n0\r\n\r\n",
            sse.len()
        ));
        let resp = http_request_with_headers(
            "POST", &format!("http://127.0.0.1:{port}/v1/chat/completions"),
            &[], Some("{}"), Duration::from_secs(5),
        ).unwrap();
        assert_eq!(resp.status, 200);
        assert!(resp.is_sse());
        assert_eq!(resp.body, sse);
        assert_eq!(resp.retry_after_ms(), None);
    }

    #[test]
    fn outbound_https_negotiates_h2_and_falls_back_http11() {
        // Provider offering h2: buffered call runs over HTTP/2.
        let (port, ca) = spawn_h2_tls_server();
        let (resp, protocol) = https_request_negotiated(
            "POST",
            &format!("https://127.0.0.1:{port}/v1/chat/completions"),
            &[
                ("Content-Type".into(), "application/json".into()),
                ("Authorization".into(), "Bearer test".into()),
            ],
            Some(r#"{"model":"m"}"#),
            Duration::from_secs(5),
            Some(&ca),
        )
        .unwrap();
        assert_eq!(protocol, NegotiatedProtocol::Http2);
        assert_eq!(resp.status, 200);
        assert!(resp.body.contains(r#""ok":true"#), "{}", resp.body);
        assert!(resp.body.contains(r#""model":"m""#), "echo: {}", resp.body);

        // Same handler behind a legacy (http/1.1-only ALPN) config:
        // clean fallback, same response shape.
        let bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let config =
            server_config_from_pem(&bundle.cert_pem, &bundle.key_pem).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler = h2_test_handler();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let config = Arc::clone(&config);
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let _ = serve_tls_connection(stream, config, handler);
                });
            }
        });
        let (resp, protocol) = https_request_negotiated(
            "POST",
            &format!("https://127.0.0.1:{port}/v1/chat/completions"),
            &[("Content-Type".into(), "application/json".into())],
            Some(r#"{"model":"m"}"#),
            Duration::from_secs(5),
            Some(&bundle.ca_cert_pem),
        )
        .unwrap();
        assert_eq!(protocol, NegotiatedProtocol::Http11);
        assert_eq!(resp.status, 200);
        assert!(resp.body.contains(r#""ok":true"#), "{}", resp.body);
    }

    #[test]
    fn outbound_https_stream_h2_incremental_and_http11() {
        // h2 provider: SSE frames arrive incrementally (first frame
        // readable before the stream ends).
        let (port, ca) = spawn_h2_tls_server();
        let mut stream = open_https_stream(
            "POST",
            &format!("https://127.0.0.1:{port}/stream"),
            &[("Content-Type".into(), "application/json".into())],
            Some("{}"),
            Duration::from_secs(5),
            Some(&ca),
        )
        .unwrap();
        assert_eq!(stream.protocol, NegotiatedProtocol::Http2);
        assert_eq!(stream.status, 200);
        let mut first = [0u8; 64];
        let n = stream.body.read(&mut first).unwrap();
        assert!(n > 0, "first SSE frame must arrive incrementally");
        let mut rest = String::new();
        stream.body.read_to_string(&mut rest).unwrap();
        let all = format!("{}{}", String::from_utf8_lossy(&first[..n]), rest);
        assert!(all.contains(r#"{"n":1}"#), "{all}");
        assert!(all.contains("[DONE]"), "{all}");

        // http/1.1-only provider: same streaming surface.
        let bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let config =
            server_config_from_pem(&bundle.cert_pem, &bundle.key_pem).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler = h2_test_handler();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let config = Arc::clone(&config);
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let _ = serve_tls_connection(stream, config, handler);
                });
            }
        });
        let mut stream = open_https_stream(
            "POST",
            &format!("https://127.0.0.1:{port}/stream"),
            &[],
            Some("{}"),
            Duration::from_secs(5),
            Some(&bundle.ca_cert_pem),
        )
        .unwrap();
        assert_eq!(stream.protocol, NegotiatedProtocol::Http11);
        let mut all = String::new();
        stream.body.read_to_string(&mut all).unwrap();
        assert!(all.contains("[DONE]"), "{all}");
    }

    #[test]
    fn outbound_broken_h2_handshake_retries_http11_once() {
        // Provider negotiates h2 but then speaks garbage instead of
        // HTTP/2; the retry offering only http/1.1 must succeed.
        // (Safe: no request was submitted on the h2 attempt.)
        let bundle = generate_ca_and_leaf(&hosts()).unwrap();
        let h2_config =
            server_config_from_pem_h2(&bundle.cert_pem, &bundle.key_pem).unwrap();
        let legacy_config =
            server_config_from_pem(&bundle.cert_pem, &bundle.key_pem).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler = h2_test_handler();
        std::thread::spawn(move || {
            // First connection: TLS with h2 ALPN, then garbage+close.
            if let Ok((sock, _)) = listener.accept() {
                if let Ok(mut stream) = accept_tls(sock, h2_config) {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf); // client preface/settings
                    let _ = stream.write_all(b"not http2 at all\r\n\r\n");
                    let _ = stream.flush();
                }
            }
            // Retry connection: plain HTTP/1.1 service.
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let config = Arc::clone(&legacy_config);
                let handler = Arc::clone(&handler);
                std::thread::spawn(move || {
                    let _ = serve_tls_connection(stream, config, handler);
                });
            }
        });
        let (resp, protocol) = https_request_negotiated(
            "POST",
            &format!("https://127.0.0.1:{port}/v1/chat/completions"),
            &[("Content-Type".into(), "application/json".into())],
            Some(r#"{"model":"m"}"#),
            Duration::from_secs(5),
            Some(&bundle.ca_cert_pem),
        )
        .unwrap();
        assert_eq!(protocol, NegotiatedProtocol::Http11);
        assert_eq!(resp.status, 200);
        assert!(resp.body.contains(r#""ok":true"#), "{}", resp.body);
    }

    #[test]
    fn outbound_h2_rejects_invalid_header_without_leaking_value() {
        let (port, ca) = spawn_h2_tls_server();
        let err = https_request_negotiated(
            "POST",
            &format!("https://127.0.0.1:{port}/v1/chat/completions"),
            &[("Authorization".into(), "Bearer bad\r\nvalue".into())],
            Some("{}"),
            Duration::from_secs(5),
            Some(&ca),
        )
        .unwrap_err();
        assert!(err.contains("Authorization"), "{err}");
        assert!(!err.contains("bad"), "value must not leak: {err}");
    }
}
