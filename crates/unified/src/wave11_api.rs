//! Wave 11 lane 4: standard JSON APIs feeding every frontend screen.
//!
//! Namespace: `/api/v1/*`, read-only (GET). These routes ride the exact
//! same gates as `/admin/*`: loopback bind, loopback `Host` on every
//! route, cross-site `Origin`/`Sec-Fetch-Site` rejection, and the
//! per-install admin token (`X-Unified-Token` or `Authorization:
//! Bearer`) checked in `admin_route` before this module is reached.
//! Nothing here weakens or bypasses those gates, and no secret value
//! (admin token, provider key, Telegram token, URL userinfo/query) is
//! ever placed in a response: every payload passes `super::redact`.
//!
//! Envelope (success): `{ok:true, data:..., meta:{version,
//! generated_at_ms, pagination?}}`. Envelope (error):
//! `{ok:false, error:{code, message}, meta:{...}}` with a matching
//! HTTP status. List endpoints accept `limit` (1..=200, default 50)
//! and `offset` (0..=100000, default 0); invalid values are a 400,
//! never silently clamped. A query parameter a route does not
//! declare is likewise a 400 (`INVALID_QUERY`), never ignored. Responses are bounded (page caps, summary
//! truncation, file-size caps) and no handler fsyncs: monitor writes
//! keep the core group-commit behaviour, and the news store is cached
//! by (path, length, mtime) so repeat reads do not reparse the file.
//!
//! Wave 12 performance: static catalog counts (media tools, website
//! sites, scanner checks, studio templates) are computed once per
//! process — rebuilding the media catalog per request made
//! `/api/v1/status` cost ~200 ms locally while sibling routes cost
//! ~1-6 ms. List handlers serialize/redact only the requested page,
//! the orchestration checkpoint is cached by (path, length, mtime)
//! like the news store, and every response carries `Server-Timing`.
//!
//! Honesty rule: sections with no persisted state yet (news store,
//! scanner last report, studio projects/queue, orchestration
//! checkpoint) read their conventional file under the data dir when
//! present and otherwise answer `available:false` with empty items —
//! never invented rows. See `docs/api-wave11.md`.

use serde_json::{json, Value};
use std::io::BufRead;
use std::sync::{Arc, Mutex, OnceLock};

use super::{
    is_secret_key, json_reply, redact, scrub_url, AdminState, Config, Gateway, HttpReply,
};
use unified_core::bug_monitor::{EventKind, Section};

pub(crate) const API_PREFIX: &str = "/api/v1";

/// Every screen route: (path, monitor operation, section, kind, screen).
/// The path doubles as the route-template bucket for HTTP counters, so
/// an attacker-chosen path can never become a metrics label.
const ROUTES: &[(&str, &str, &str)] = &[
    ("/api/v1", "api_index", "dashboard"),
    ("/api/v1/dashboard", "api_dashboard", "dashboard"),
    ("/api/v1/status", "api_status", "dashboard"),
    ("/api/v1/models", "api_models", "models"),
    ("/api/v1/providers", "api_providers", "models"),
    ("/api/v1/usage", "api_usage", "usage"),
    ("/api/v1/monitor/timeline", "api_monitor_timeline", "monitor"),
    ("/api/v1/monitor/issues", "api_monitor_issues", "monitor"),
    ("/api/v1/telegram/status", "api_telegram_status", "telegram"),
    ("/api/v1/telegram/review-queue", "api_telegram_review_queue", "telegram"),
    ("/api/v1/telegram/dashboard", "api_telegram_dashboard", "telegram"),
    ("/api/v1/news/headlines", "api_news_headlines", "news"),
    ("/api/v1/news/search", "api_news_search", "news"),
    // Wave 17: news public/admin handlers wired read-only behind the
    // same admin-token gate (the gateway owns /v1/*, so the news
    // contract shapes ride the screen-API namespace, not a public
    // unauthenticated /v1/news/*). {id} templates match one segment.
    ("/api/v1/news/home", "api_news_home", "news"),
    ("/api/v1/news/articles", "api_news_articles", "news"),
    ("/api/v1/news/articles/{id}", "api_news_article", "news"),
    ("/api/v1/news/articles/{id}/related", "api_news_article_related", "news"),
    ("/api/v1/news/categories", "api_news_categories", "news"),
    ("/api/v1/news/provinces", "api_news_provinces", "news"),
    ("/api/v1/news/provinces/{id}/articles", "api_news_province_articles", "news"),
    ("/api/v1/news/sources", "api_news_sources", "news"),
    ("/api/v1/news/sources/{id}", "api_news_source", "news"),
    ("/api/v1/news/clusters/{id}", "api_news_cluster", "news"),
    ("/api/v1/news/trending", "api_news_trending", "news"),
    ("/api/v1/news/notifications", "api_news_notifications", "news"),
    ("/api/v1/news/dashboard", "api_news_dashboard", "news"),
    ("/api/v1/news/reference", "api_news_reference", "news"),
    ("/api/v1/news/feeds", "api_news_feeds", "news"),
    ("/api/v1/news/activation", "api_news_activation", "news"),
    ("/api/v1/scanner/checks", "api_scanner_checks", "scanner"),
    ("/api/v1/scanner/last-report", "api_scanner_last_report", "scanner"),
    ("/api/v1/studio/projects", "api_studio_projects", "studio"),
    ("/api/v1/studio/templates", "api_studio_templates", "studio"),
    ("/api/v1/studio/queue", "api_studio_queue", "studio"),
    ("/api/v1/orchestration/runs", "api_orchestration_runs", "orchestration"),
];

pub(crate) fn is_api_path(path: &str) -> bool {
    path == API_PREFIX || path.starts_with("/api/v1/")
}

/// Known route template for counter/metrics bucketing; unknown API
/// paths collapse to one bucket.
pub(crate) fn route_template(path: &str) -> Option<&'static str> {
    if !is_api_path(path) {
        return None;
    }
    ROUTES
        .iter()
        .find(|(p, _, _)| route_matches(p, path))
        .map(|(p, _, _)| *p)
        .or(Some("/api/v1/<unknown>"))
}

/// Allowlisted monitor operation + taxonomy-clean section/kind.
pub(crate) fn monitor_taxonomy(path: &str) -> (&'static str, Section, EventKind) {
    let op = ROUTES
        .iter()
        .find(|(p, _, _)| route_matches(p, path))
        .map(|(_, op, _)| *op)
        .unwrap_or("api_unknown_route");
    let (section, kind) = if path.starts_with("/api/v1/telegram/") {
        // Same section/kind as the existing /admin/telegram surface.
        (Section::Telegram, EventKind::Tool)
    } else if path.starts_with("/api/v1/news/") {
        (Section::News, EventKind::News)
    } else if path.starts_with("/api/v1/scanner/") {
        (Section::Scanner, EventKind::Scanner)
    } else if path.starts_with("/api/v1/studio/") {
        (Section::Media, EventKind::Media)
    } else if path.starts_with("/api/v1/orchestration/") {
        (Section::Orchestration, EventKind::Orchestration)
    } else {
        (Section::Gateway, EventKind::Gateway)
    };
    (op, section, kind)
}

/// Route-template match: exact, or a `{id}` segment matching exactly
/// one non-empty path segment (never recorded anywhere).
fn route_matches(template: &str, path: &str) -> bool {
    if !template.contains("{id}") {
        return template == path;
    }
    let mut t = template.split('/');
    let mut p = path.split('/');
    loop {
        match (t.next(), p.next()) {
            (None, None) => return true,
            (Some("{id}"), Some(seg)) if !seg.is_empty() => {}
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
    }
}

/// The `{id}` segment of a matched template path, percent-decoded.
fn route_id(template: &str, path: &str) -> Option<String> {
    template
        .split('/')
        .zip(path.split('/'))
        .find(|(t, _)| *t == "{id}")
        .and_then(|(_, seg)| pct_decode(seg))
        .filter(|id| !id.is_empty() && id.chars().count() <= 200)
}

// --- envelope -------------------------------------------------------------

fn meta(pagination: Option<Value>) -> Value {
    let mut m = json!({
        "version": "v0.1",
        "generated_at_ms": unified_core::now_ms() as u64,
    });
    if let Some(p) = pagination {
        m["pagination"] = p;
    }
    m
}

/// Response scrubber: like `super::redact`, but state booleans and
/// variable *names* (`token_configured`, `token_env`, `api_key_env`)
/// stay readable — only secret values are masked. String values also
/// get URL userinfo/query stripping and `token=...`-style evidence
/// scrubbing, so a saved scanner report cannot leak a credential that
/// was pasted into a finding.
fn scrub_value(value: &Value) -> Value {
    const KEEP: &[&str] = &[
        "token_configured",
        "token_format_valid",
        "token_env",
        "api_key_env",
        "api_key_env_set",
    ];
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let value = if !KEEP.contains(&k.as_str()) && is_secret_key(k) {
                        json!("***redacted***")
                    } else {
                        scrub_value(v)
                    };
                    (k.clone(), value)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(scrub_value).collect()),
        Value::String(text) => {
            // Allocation-free checks (wave 12): most strings are ids,
            // titles and statuses; do not lowercase-copy every one.
            let bytes = text.as_bytes();
            let starts_ci = |prefix: &str| {
                bytes.len() >= prefix.len()
                    && bytes[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
            };
            let mut out = if starts_ci("http://")
                || starts_ci("https://")
                || text.starts_with("//")
            {
                scrub_url(text)
            } else {
                text.clone()
            };
            // Gate must name every spaced/colon form too, not only
            // `key=value`: `Cookie: session=<v>`, `x-api-key: <v>`,
            // `Bearer <v>` and `"api_key": "<v>"` previously never
            // reached the redactor and leaked through API responses.
            if ["token=", "token:", "password=", "password:", "passwd",
                "secret=", "secret:", "api_key", "api-key", "apikey",
                "authorization:", "cookie:", "set-cookie:", "bearer ",
                "access_token", "refresh_token", "client_secret",
                "private_key", "session="]
                .iter()
                .any(|k| contains_ascii_ci(text, k))
            {
                out = unified_scanner::catalog::redact_evidence(
                    &out,
                    unified_scanner::export::RedactionLevel::Standard,
                );
            }
            Value::String(out)
        }
        other => other.clone(),
    }
}

/// Case-insensitive ASCII substring search without allocating.
fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    !n.is_empty()
        && h.len() >= n.len()
        && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn ok(data: Value) -> HttpReply {
    json_reply(200, json!({"ok": true, "data": scrub_value(&data), "meta": meta(None)}))
}

fn ok_page(items: Vec<Value>, page: &Page, total: usize, extra: Value) -> HttpReply {
    let mut data = json!({"items": items});
    if let Value::Object(map) = extra {
        for (k, v) in map {
            data[k] = v;
        }
    }
    let has_more = page.offset.saturating_add(page.limit) < total;
    let pagination = json!({
        "limit": page.limit,
        "offset": page.offset,
        "total": total,
        "has_more": has_more,
        "next_offset": if has_more { json!(page.offset + page.limit) } else { Value::Null },
    });
    json_reply(
        200,
        json!({"ok": true, "data": scrub_value(&data), "meta": meta(Some(pagination))}),
    )
}

pub(crate) fn error_reply(status: u16, code: &str, message: &str) -> HttpReply {
    let (_, ctype, mut headers, _) = json_reply(status, json!({}));
    if status == 405 {
        headers.push(("Allow".into(), "GET".into()));
    }
    if status == 401 {
        headers.push((
            "WWW-Authenticate".into(),
            "Bearer realm=\"unified-admin\"".into(),
        ));
    }
    (
        status,
        ctype,
        headers,
        json!({
            "ok": false,
            "error": {"code": code, "message": message},
            "meta": meta(None),
        })
        .to_string(),
    )
}

// --- query parsing --------------------------------------------------------

fn pct_decode(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                let hex = raw.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// First value of `key`, percent-decoded. Query strings are capped so a
/// hostile query cannot force unbounded work; values over 512 chars are
/// rejected by callers that accept free text.
fn param(query: &str, key: &str) -> Option<String> {
    if query.len() > 4096 {
        return None;
    }
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == key {
            pct_decode(v)
        } else {
            None
        }
    })
}

#[derive(Debug, Clone, Copy)]
struct Page {
    limit: usize,
    offset: usize,
}

fn parse_page(query: &str) -> Result<Page, HttpReply> {
    // Bug hunt 2026-12-26: a malformed percent-encoding, a duplicate
    // limit/offset key, or an over-long query used to fall back to
    // the defaults silently, contradicting the documented
    // "invalid values are a 400, never silently clamped".
    let invalid = || {
        error_reply(
            400,
            "INVALID_PAGINATION",
            "limit must be 1..=200 and offset 0..=100000",
        )
    };
    if query.len() > 4096 {
        return Err(invalid());
    }
    let parse = |key: &str, default: usize, max: usize| -> Result<usize, HttpReply> {
        let mut values = query.split('&').filter_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            (k == key).then_some(v)
        });
        match (values.next(), values.next()) {
            (None, _) => Ok(default),
            (Some(_), Some(_)) => Err(invalid()),
            (Some(raw), None) => pct_decode(raw)
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|n| *n <= max && (key != "limit" || *n >= 1))
                .ok_or_else(invalid),
        }
    };
    Ok(Page {
        limit: parse("limit", 50, 200)?,
        offset: parse("offset", 0, 100_000)?,
    })
}

/// Query parameters each route declares (the documented contract in
/// `docs/api-wave11.md` plus the wave-17 news routes' handler
/// parameters). `None` = not a known route (the router answers 404;
/// parameter validation must not turn that into a 400). List routes
/// declare `limit`/`offset`; the wave-17 news routes all run
/// `parse_page`, so they declare both even where only `limit` pages
/// the result. Non-list routes declare none.
fn allowed_query_params(path: &str) -> Option<&'static [&'static str]> {
    const NONE: &[&str] = &[];
    const PAGE: &[&str] = &["limit", "offset"];
    Some(match path {
        "/api/v1" | "/api/v1/dashboard" | "/api/v1/status"
        | "/api/v1/usage" | "/api/v1/telegram/status"
        | "/api/v1/telegram/dashboard" | "/api/v1/scanner/last-report" => NONE,
        "/api/v1/models" | "/api/v1/providers"
        | "/api/v1/telegram/review-queue" | "/api/v1/studio/projects"
        | "/api/v1/studio/queue" | "/api/v1/orchestration/runs"
        | "/api/v1/news/categories" | "/api/v1/news/provinces"
        | "/api/v1/news/sources" | "/api/v1/news/dashboard"
        | "/api/v1/news/reference" => PAGE,
        "/api/v1/monitor/timeline" => &["limit", "offset", "section"],
        "/api/v1/monitor/issues" => &["limit", "offset", "status"],
        "/api/v1/news/headlines" | "/api/v1/news/search" =>
            &["limit", "offset", "q", "category", "language"],
        "/api/v1/news/home" =>
            &["limit", "offset", "language", "topics", "province"],
        "/api/v1/news/articles" => &["limit", "offset", "breaking",
            "featured", "has_image", "sort", "q", "category", "province",
            "source", "language", "cursor"],
        "/api/v1/news/trending" =>
            &["limit", "offset", "window_hours", "window"],
        "/api/v1/news/notifications" => &["limit", "offset", "since_ms"],
        "/api/v1/news/feeds" => &["limit", "offset", "q", "health",
            "sourceType", "language", "categoryKey"],
        "/api/v1/news/activation" => &["limit", "offset", "wave"],
        "/api/v1/scanner/checks" =>
            &["limit", "offset", "category", "severity"],
        "/api/v1/studio/templates" =>
            &["limit", "offset", "q", "category"],
        _ if route_matches("/api/v1/news/articles/{id}/related", path) => PAGE,
        _ if route_matches("/api/v1/news/articles/{id}", path) => PAGE,
        _ if route_matches("/api/v1/news/provinces/{id}/articles", path) =>
            &["limit", "offset", "cursor"],
        _ if route_matches("/api/v1/news/sources/{id}", path) => PAGE,
        _ if route_matches("/api/v1/news/clusters/{id}", path) => PAGE,
        _ => return None,
    })
}

/// Reject any query parameter the route does not declare (400
/// `INVALID_QUERY`), including percent-encoded spellings of a
/// declared name (handlers read raw names, so an encoded key would
/// otherwise be silently ignored) and bare keys with no `=value`.
/// The offending key is never echoed; the allowed names are static.
fn validate_query_params(path: &str, query: &str) -> Result<(), HttpReply> {
    let Some(allowed) = allowed_query_params(path) else {
        return Ok(());
    };
    if query.len() > 4096 {
        return Err(error_reply(
            400, "INVALID_QUERY", "query string is too long"));
    }
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let key = match pair.split_once('=') {
            Some((k, _)) if !k.is_empty() => k,
            _ => {
                return Err(error_reply(
                    400,
                    "INVALID_QUERY",
                    "query parameters must be name=value pairs",
                ))
            }
        };
        if !allowed.contains(&key) {
            return Err(error_reply(
                400,
                "INVALID_QUERY",
                &format!(
                    "unknown query parameter for this route (allowed: {})",
                    if allowed.is_empty() {
                        "none".to_string()
                    } else {
                        allowed.join(", ")
                    }),
            ));
        }
    }
    Ok(())
}

fn page_slice<'a, T>(items: &'a [T], page: &Page) -> &'a [T] {
    let start = page.offset.min(items.len());
    let end = start.saturating_add(page.limit).min(items.len());
    &items[start..end]
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max).collect();
        out.push_str("...");
        out
    }
}

fn basename(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

// --- shared section payloads ----------------------------------------------

fn providers_json(cfg: &Config, gw: &Gateway) -> Vec<Value> {
    let snapshot = gw.routing_snapshot();
    let rows = snapshot["providers"].as_array().cloned().unwrap_or_default();
    cfg.providers
        .iter()
        .map(|p| {
            let live = rows.iter().find(|r| r["provider"].as_str() == Some(&p.id));
            json!({
                "id": p.id,
                "kind": p.kind,
                "base_url": scrub_url(&p.base_url),
                "enabled": p.enabled,
                "priority": p.priority,
                "models": p.models,
                "model_count": p.models.len(),
                // Variable name only; the value never leaves the process.
                "api_key_env": p.api_key_env,
                "api_key_env_set": p.api_key_env.as_ref().map(|e| {
                    std::env::var(e).map(|x| !x.trim().is_empty()).unwrap_or(false)
                }),
                "breaker": live.map(|r| r["breaker"].clone()),
                "health": live.map(|r| r["health"].clone()),
                "usage": live.map(|r| r["usage"].clone()),
            })
        })
        .collect()
}

/// Catalog sizes that cannot change while the process runs. Building
/// the media catalog is the expensive one (~100 ms measured locally);
/// computing it per request dominated `/api/v1/status` latency.
struct StaticCounts {
    website_sites: usize,
    website_mapped: usize,
    media_tools: usize,
    media_dispatchable: usize,
    scanner_checks: usize,
    studio_templates: usize,
}

fn static_counts() -> &'static StaticCounts {
    static COUNTS: OnceLock<StaticCounts> = OnceLock::new();
    COUNTS.get_or_init(|| StaticCounts {
        website_sites: unified_website::sites().len(),
        website_mapped: unified_website::sites().iter().filter(|s| s.mapped).count(),
        media_tools: unified_media::media_tool_names().len(),
        media_dispatchable: unified_media::media_dispatchable_count(),
        scanner_checks: unified_scanner::catalog::CATALOG.len(),
        studio_templates: unified_media::studio_gallery::gallery().len(),
    })
}

fn light_status(cfg: &Config, admin: &AdminState) -> Value {
    // Deliberately no monitor-file scan (legacy status() counts lines);
    // the dashboard must stay fast however large bugs.jsonl grows.
    let counts = static_counts();
    let enabled = cfg.providers.iter().filter(|p| p.enabled).count();
    json!({
        "tool": "unified",
        "version": "v0.1",
        "uptime_ms": unified_core::now_ms().saturating_sub(admin.live.started_ms) as u64,
        "bind": "127.0.0.1",
        "port": cfg.port,
        "sections": {
            "gateway": {"role": "model gateway", "providers": cfg.providers.len(),
                        "providers_enabled": enabled,
                        "models_enabled": cfg.providers.iter().filter(|p| p.enabled)
                            .map(|p| p.models.len()).sum::<usize>(),
                        "tls_enabled": cfg.tls.enabled},
            "orchestration": {"role": "agent orchestration", "dag": true, "verifier": true, "memory": true},
            "website": {"role": "website models", "sites": counts.website_sites,
                        "mapped": counts.website_mapped},
            "media": {"role": "media studio", "tools": counts.media_tools,
                      "dispatchable": counts.media_dispatchable},
            "news": {"role": "news feeds and reader", "feeds_configured": cfg.news_feeds.len()},
            "scanner": {"role": "host scanner",
                        "checks": counts.scanner_checks,
                        "probes": ["dns", "tcp", "http-banner", "confidence"]},
            "telegram": {"role": "telegram management and automation (Bot API only)",
                         "token_env": "UNIFIED_TELEGRAM_BOT_TOKEN",
                         "token_configured": std::env::var("UNIFIED_TELEGRAM_BOT_TOKEN")
                             .map(|v| !v.trim().is_empty()).unwrap_or(false)},
        },
    })
}

fn data_path(admin: &AdminState, parts: &[&str]) -> std::path::PathBuf {
    let mut p = std::path::PathBuf::from(&admin.data_dir);
    for part in parts {
        p.push(part);
    }
    p
}

/// Read a JSON file with a hard size cap. `Ok(None)` = absent (honest
/// empty state); `Err(())` = present but unreadable/corrupt/oversized.
fn read_json_capped(path: &std::path::Path, cap: u64) -> Result<Option<Value>, ()> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if !meta.is_file() || meta.len() > cap {
        return Err(());
    }
    let text = std::fs::read_to_string(path).map_err(|_| ())?;
    serde_json::from_str(&text).map(Some).map_err(|_| ())
}

// --- news (cached store) ----------------------------------------------------

struct NewsCache {
    key: (String, u64, i128),
    db: Arc<unified_news::store::NewsDb>,
}

fn news_db(admin: &AdminState) -> Result<Arc<unified_news::store::NewsDb>, HttpReply> {
    let path = data_path(admin, &["news.jsonl"]);
    let (len, mtime) = match std::fs::metadata(&path) {
        Ok(m) => {
            if m.len() > 32 * 1024 * 1024 {
                return Err(error_reply(
                    503,
                    "NEWS_STORE_TOO_LARGE",
                    "news store exceeds the 32 MiB read cap",
                ));
            }
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i128)
                .unwrap_or(0);
            (m.len(), mtime)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (0, 0),
        Err(_) => {
            return Err(error_reply(
                503,
                "NEWS_STORE_UNAVAILABLE",
                "news store is unreadable",
            ))
        }
    };
    let key = (path.display().to_string(), len, mtime);
    static CACHE: OnceLock<Mutex<Option<NewsCache>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = guard.as_ref().filter(|c| c.key == key) {
            return Ok(Arc::clone(&hit.db));
        }
    }
    // Parse outside the lock; a corrupt store is a 503, never a panic
    // and never a partially invented headline list. The error detail
    // (which contains a filesystem path) is not echoed.
    let db = unified_news::store::NewsDb::open(&path).map_err(|_| {
        error_reply(503, "NEWS_STORE_UNAVAILABLE", "news store is corrupt or unreadable")
    })?;
    let db = Arc::new(db);
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(NewsCache { key, db: Arc::clone(&db) });
    Ok(db)
}

fn news_page(
    admin: &AdminState,
    cfg: &Config,
    query: &str,
    search: bool,
) -> HttpReply {
    let page = match parse_page(query) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let q = param(query, "q").unwrap_or_default();
    if search && q.trim().chars().count() < 2 {
        return error_reply(400, "INVALID_QUERY", "q is required (min length 2)");
    }
    if q.chars().count() > 200 {
        return error_reply(400, "INVALID_QUERY", "q must be at most 200 characters");
    }
    let category = param(query, "category").filter(|s| !s.is_empty());
    let language = param(query, "language").filter(|s| !s.is_empty());
    if let Some(l) = &language {
        if !["fa", "ps", "en"].contains(&l.as_str()) {
            return error_reply(400, "INVALID_QUERY", "language must be one of: fa, ps, en");
        }
    }
    let db = match news_db(admin) {
        Ok(db) => db,
        Err(r) => return r,
    };
    let tokens: Vec<String> = q
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    let mut matched: Vec<&unified_news::store::Article> = db
        .articles
        .iter()
        .filter(|a| a.is_public())
        .filter(|a| {
            category
                .as_deref()
                .map(|c| a.category_ids.iter().any(|id| id == c))
                .unwrap_or(true)
        })
        .filter(|a| language.as_deref().map(|l| a.language == l).unwrap_or(true))
        .filter(|a| {
            // No per-article lowercase copies (wave 12): ASCII
            // case-insensitive search over the original fields.
            tokens.iter().all(|t| {
                contains_ascii_ci(&a.title, t)
                    || contains_ascii_ci(&a.summary, t)
                    || contains_ascii_ci(&a.source_name, t)
            })
        })
        .collect();
    matched.sort_by(|a, b| {
        let ka = a.published_ms.unwrap_or(a.discovered_ms as i64);
        let kb = b.published_ms.unwrap_or(b.discovered_ms as i64);
        kb.cmp(&ka).then_with(|| b.id.cmp(&a.id))
    });
    let total = matched.len();
    let items: Vec<Value> = page_slice(&matched, &page)
        .iter()
        .map(|a| {
            let mut v = unified_news::api::article_json(&db, a);
            // Headlines are bounded: no full text on a list screen.
            if let Value::Object(map) = &mut v {
                map.remove("feedContent");
                if let Some(Value::String(s)) = map.get_mut("summary") {
                    *s = truncate_chars(s, 280);
                }
            }
            v
        })
        .collect();
    ok_page(
        items,
        &page,
        total,
        json!({
            "available": true,
            "store_articles": db.len(),
            "feeds_configured": cfg.news_feeds.len(),
            "query": if search { json!(q.trim()) } else { Value::Null },
            "note": "headlines come from the local news store (data_dir/news.jsonl); an empty store means no feed ingest has run yet, not that there is no news",
        }),
    )
}


/// Map a news handler result into the screen-API envelope. The
/// handler's own status/code are preserved; its message names at
/// most an id the caller supplied.
fn news_result(result: Result<Value, unified_news::api::ApiError>) -> HttpReply {
    match result {
        Ok(v) => ok(v),
        Err(e) => error_reply(e.status, e.code, &e.message),
    }
}

fn news_bool(query: &str, key: &str) -> Result<bool, HttpReply> {
    match param(query, key).as_deref() {
        None | Some("") | Some("0") | Some("false") => Ok(false),
        Some("1") | Some("true") => Ok(true),
        Some(_) => Err(error_reply(
            400,
            "INVALID_QUERY",
            "boolean query parameters accept 1/true or 0/false",
        )),
    }
}

fn news_language(query: &str) -> Result<Option<String>, HttpReply> {
    let language = param(query, "language").filter(|s| !s.is_empty());
    if let Some(l) = &language {
        if !["fa", "ps", "en"].contains(&l.as_str()) {
            return Err(error_reply(
                400,
                "INVALID_QUERY",
                "language must be one of: fa, ps, en",
            ));
        }
    }
    Ok(language)
}

/// Wave-17 news routes: the pure public/admin handlers from
/// `unified_news::{api,admin}` over the cached local store and the
/// bundled vetted feed pack. Read-only; mutations (feed CRUD, push
/// send, editorial writes, auth sessions) stay unwired until a
/// persisted operator pack + user store exist — see
/// docs/traceability-index.md. Returns None for non-news paths.
/// Sources payload with stored counts that match the store.
/// Wave 21 verify: bundled sources read "0 stored" while 146
/// stories were stored, because older ingests recorded the feed
/// URL as `source_name` and the registry counted only the
/// bundled title (and listed the URL as a duplicate source).
/// Count by title OR feed URL; drop the URL-named duplicates.
fn news_sources_payload(
    db: &unified_news::store::NewsDb,
) -> Value {
    let pack = unified_news::bundled::bundled_pack();
    let mut v = unified_news::admin::sources_registry(db, &pack);
    let feed_urls: Vec<&str> =
        pack.feeds.iter().map(|f| f.xml_url.as_str()).collect();
    if let Some(items) = v["items"].as_array_mut() {
        items.retain(|item| {
            let name = item["name"].as_str().unwrap_or("");
            item["feedUrl"].is_string() || !feed_urls.contains(&name)
        });
        for item in items.iter_mut() {
            let name = item["name"].as_str().unwrap_or("").to_string();
            let feed_url =
                item["feedUrl"].as_str().unwrap_or("").to_string();
            let count = db.articles.iter()
                .filter(|a| a.is_public()
                    && (a.source_name == name
                        || (!feed_url.is_empty()
                            && a.source_name == feed_url)))
                .count();
            item["articleCount"] = json!(count);
            item["stored_count"] = json!(count);
        }
    }
    v["stored_total"] = json!(db.articles.iter()
        .filter(|a| a.is_public()).count());
    v["source_pack"] =
        json!("bundled vetted pack (operator pack persistence not wired yet)");
    v
}

fn reader_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;")
        .replace('>', "&gt;").replace('"', "&quot;")
}

/// Reader search page, wired in the unified binary. Wave 21
/// verify: `/reader/search?q=Kabul` rendered "No stories yet"
/// for a stored English story because the news crate's render
/// filtered by the reader settings language (default fa), and
/// its form had no action/method so submitting dropped `q`.
/// An explicit search is not language-filtered here.
fn reader_search_html(
    db: &unified_news::store::NewsDb,
    query: &str,
) -> String {
    let mut body = format!(
        "<h2>Search</h2><form method=\"get\" action=\"/reader/search\">\
         <label>Search <input name=\"q\" value=\"{}\"></label>\
         <button type=\"submit\">Search</button></form>",
        reader_escape(query));
    if query.trim().chars().count() >= 2 {
        match unified_news::api::search_articles_ranked(
            db, query, None, None, 30)
        {
            Ok(results) => {
                let items = results["items"].as_array()
                    .cloned().unwrap_or_default();
                if items.is_empty() {
                    body.push_str(&format!(
                        "<p class=\"muted\">No stories match \
                         &ldquo;{}&rdquo; in the local store yet. \
                         Fetch a feed from the News panel, then \
                         search again.</p>",
                        reader_escape(query)));
                } else {
                    body.push_str(&format!(
                        "<p class=\"muted\">{} result(s) for \
                         &ldquo;{}&rdquo;</p>",
                        items.len(), reader_escape(query)));
                    for item in &items {
                        let id = item["id"].as_str().unwrap_or("");
                        let title =
                            item["title"].as_str().unwrap_or("Untitled");
                        let source = item["source"]["name"]
                            .as_str().unwrap_or("");
                        let summary =
                            item["summary"].as_str().unwrap_or("");
                        body.push_str(&format!(
                            "<article class=\"card\">\
                             <h3><a href=\"/reader/article/{}\">{}</a></h3>",
                            reader_escape(id), reader_escape(title)));
                        if !summary.is_empty() {
                            body.push_str(&format!(
                                "<p>{}</p>", reader_escape(summary)));
                        }
                        if !source.is_empty() {
                            body.push_str(&format!(
                                "<p class=\"muted\">{}</p>",
                                reader_escape(source)));
                        }
                        body.push_str("</article>");
                    }
                }
            }
            Err(e) => {
                body.push_str(&format!(
                    "<p class=\"muted\">Search failed: {}</p>",
                    reader_escape(&e.message)));
            }
        }
    } else if !query.trim().is_empty() {
        body.push_str(
            "<p class=\"muted\">Type at least 2 characters to \
             search the stored stories.</p>");
    }
    format!(
        "<!DOCTYPE html><html lang=\"en\" dir=\"ltr\"><head>\
         <meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, \
         initial-scale=1\"><title>Search — News reader</title>\
         </head><body><nav><a href=\"/reader/\">Home</a> \
         <a href=\"/reader/search\">Search</a> \
         <a href=\"/reader/saved\">Saved</a> \
         <a href=\"/reader/settings\">Settings</a></nav>\
         <main>{body}</main></body></html>")
}


fn news_route(
    path: &str,
    query: &str,
    cfg: &Config,
    admin: &AdminState,
) -> Option<HttpReply> {
    use unified_news::{admin as news_admin, api as news_api, bundled};
    if !path.starts_with("/api/v1/news/") {
        return None;
    }
    let page = match parse_page(query) {
        Ok(p) => p,
        Err(r) => return Some(r),
    };
    // Categories/reference shapes need no store read for categories.
    if path == "/api/v1/news/categories" {
        return Some(ok(news_api::categories()));
    }
    let db = match news_db(admin) {
        Ok(db) => db,
        Err(r) => return Some(r),
    };
    let reply = match path {
        "/api/v1/news/home" => {
            let language = match news_language(query) {
                Ok(l) => l,
                Err(r) => return Some(r),
            };
            let topics: Vec<String> = param(query, "topics")
                .map(|t| {
                    t.split(',')
                        .map(|x| x.trim().to_string())
                        .filter(|x| !x.is_empty() && x.chars().count() <= 64)
                        .take(8)
                        .collect()
                })
                .unwrap_or_default();
            ok(news_api::home_with_topics(
                &db,
                param(query, "province").filter(|s| !s.is_empty()).as_deref(),
                language.as_deref(),
                &topics,
            ))
        }
        "/api/v1/news/articles" => {
            let (breaking, featured, has_image) = match (
                news_bool(query, "breaking"),
                news_bool(query, "featured"),
                news_bool(query, "has_image"),
            ) {
                (Ok(a), Ok(b), Ok(c)) => (a, b, c),
                (Err(r), _, _) | (_, Err(r), _) | (_, _, Err(r)) => return Some(r),
            };
            let sort = match param(query, "sort").as_deref() {
                None | Some("") | Some("newest") => {
                    unified_news::store::QuerySort::Newest
                }
                Some("oldest") => unified_news::store::QuerySort::Oldest,
                Some("relevance") => unified_news::store::QuerySort::Relevance,
                Some(_) => {
                    return Some(error_reply(
                        400,
                        "INVALID_QUERY",
                        "sort must be one of: newest, oldest, relevance",
                    ))
                }
            };
            let q = param(query, "q").filter(|s| !s.trim().is_empty());
            if q.as_deref().is_some_and(|t| t.chars().count() > 200) {
                return Some(error_reply(
                    400,
                    "INVALID_QUERY",
                    "q must be at most 200 characters",
                ));
            }
            news_result(news_api::list_articles(
                &db,
                &unified_news::store::ArticleQuery {
                    category_id: param(query, "category").filter(|s| !s.is_empty()),
                    province_id: param(query, "province").filter(|s| !s.is_empty()),
                    source_id: param(query, "source").filter(|s| !s.is_empty()),
                    language: match news_language(query) {
                        Ok(l) => l,
                        Err(r) => return Some(r),
                    },
                    search: q,
                    breaking_only: breaking,
                    has_image_only: has_image,
                    featured_only: featured,
                    sort,
                    limit: page.limit.min(100),
                    cursor: param(query, "cursor").filter(|s| !s.is_empty()),
                    ..Default::default()
                },
            ))
        }
        "/api/v1/news/provinces" => ok(news_api::provinces(&db)),
        "/api/v1/news/sources" => ok(news_sources_payload(&db)),
        "/api/v1/news/trending" => {
            let window = match param(query, "window_hours")
                .or_else(|| param(query, "window"))
            {
                None => 24,
                Some(v) => match v.parse::<u32>() {
                    Ok(n) => n,
                    Err(_) => {
                        return Some(error_reply(
                            400,
                            "INVALID_QUERY",
                            "window_hours must be an integer 1..=168",
                        ))
                    }
                },
            };
            news_result(news_api::trending(
                &db,
                window,
                page.limit,
                unified_core::now_ms(),
            ))
        }
        "/api/v1/news/notifications" => {
            let since = match param(query, "since_ms") {
                None => 0,
                Some(v) => match v.parse::<u128>() {
                    Ok(n) => n,
                    Err(_) => {
                        return Some(error_reply(
                            400,
                            "INVALID_QUERY",
                            "since_ms must be a non-negative integer",
                        ))
                    }
                },
            };
            ok(news_api::notifications(&db, since, page.limit))
        }
        "/api/v1/news/dashboard" => {
            // No persisted feed states / import history / push ledger
            // yet: empty inputs, stated in the payload, never invented.
            let mut v = news_admin::dashboard(
                &db,
                &bundled::bundled_pack(),
                &[],
                &news_admin::ImportHistory::new(),
                &news_admin::PushLedger::new(),
                unified_core::now_ms(),
            );
            v["feeds_configured"] = json!(cfg.news_feeds.len());
            v["note"] = json!("feed health states, import history and push ledger are not persisted yet; their dashboard blocks are empty, article counts are from the local store");
            ok(v)
        }
        "/api/v1/news/reference" => ok(news_admin::reference(&db)),
        "/api/v1/news/feeds" => ok(news_admin::list_feeds(
            &bundled::bundled_pack(),
            &[],
            param(query, "q").filter(|s| !s.is_empty()).as_deref(),
            param(query, "health").filter(|s| !s.is_empty()).as_deref(),
            param(query, "sourceType").filter(|s| !s.is_empty()).as_deref(),
            param(query, "language").filter(|s| !s.is_empty()).as_deref(),
            param(query, "categoryKey").filter(|s| !s.is_empty()).as_deref(),
            page.limit,
            page.offset,
        )),
        "/api/v1/news/activation" => match param(query, "wave") {
            None => ok(news_admin::activation_waves(&bundled::bundled_pack())),
            Some(v) => match v.parse::<u8>() {
                Ok(wave) => {
                    news_result(news_admin::activation_plan(&bundled::bundled_pack(), wave))
                }
                Err(_) => error_reply(400, "INVALID_QUERY", "wave must be 1..=4"),
            },
        },
        _ if route_matches("/api/v1/news/articles/{id}/related", path) => {
            match route_id("/api/v1/news/articles/{id}/related", path) {
                Some(id) => news_result(news_api::related_articles(&db, &id, page.limit)),
                None => error_reply(400, "INVALID_QUERY", "article id is required"),
            }
        }
        _ if route_matches("/api/v1/news/articles/{id}", path) => {
            match route_id("/api/v1/news/articles/{id}", path) {
                Some(id) => news_result(news_api::get_article(&db, &id)),
                None => error_reply(400, "INVALID_QUERY", "article id is required"),
            }
        }
        _ if route_matches("/api/v1/news/provinces/{id}/articles", path) => {
            match route_id("/api/v1/news/provinces/{id}/articles", path) {
                Some(id) => news_result(news_api::province_articles(
                    &db,
                    &id,
                    param(query, "cursor").filter(|s| !s.is_empty()),
                    page.limit.min(100),
                )),
                None => error_reply(400, "INVALID_QUERY", "province id is required"),
            }
        }
        _ if route_matches("/api/v1/news/sources/{id}", path) => {
            match route_id("/api/v1/news/sources/{id}", path) {
                Some(id) => news_result(news_api::source_by_id(&db, &id)),
                None => error_reply(400, "INVALID_QUERY", "source id is required"),
            }
        }
        _ if route_matches("/api/v1/news/clusters/{id}", path) => {
            match route_id("/api/v1/news/clusters/{id}", path) {
                Some(id) => news_result(news_api::cluster_articles(&db, &id)),
                None => error_reply(400, "INVALID_QUERY", "cluster id is required"),
            }
        }
        _ => return None,
    };
    Some(reply)
}

// --- studio / scanner / orchestration state --------------------------------

fn studio_projects(admin: &AdminState) -> (Vec<Value>, usize, bool) {
    let dir = data_path(admin, &["studio", "projects"]);
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(_) => return (Vec::new(), 0, false),
    };
    let mut files: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "json").unwrap_or(false))
        .take(500)
        .collect();
    files.sort();
    let mut items = Vec::new();
    let mut invalid = 0usize;
    for path in files {
        let parsed = read_json_capped(&path, 1024 * 1024)
            .ok()
            .flatten()
            .and_then(|v| {
                serde_json::from_value::<unified_media::studio_project::StudioProject>(v).ok()
            });
        match parsed {
            Some(project) => {
                let problems = project.validate().map(|_| 0).unwrap_or_else(|e| e.len());
                items.push(json!({
                    "id": path.file_stem().map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    "name": truncate_chars(&project.name, 120),
                    "language": project.language,
                    "scenes": project.scenes.len(),
                    "audio_tracks": project.audio_tracks.len(),
                    "subtitle_tracks": project.subtitle_tracks.len(),
                    "duration_secs": project.total_duration_secs(),
                    "valid": problems == 0,
                    "validation_problems": problems,
                }));
            }
            None => invalid += 1,
        }
    }
    (items, invalid, true)
}

/// Saved render queue: accepts the media crate `BatchQueue` shape
/// (`{jobs:[...]}`) and the richer `StudioQueue` shape
/// (`{queue:{jobs:[...]}, state:{<id>:{progress_percent, stage, ...}}}`),
/// returning jobs plus per-job progress state when present.
fn studio_queue(
    admin: &AdminState,
) -> Result<Option<(unified_media::studio_render::BatchQueue, Value)>, ()> {
    let path = data_path(admin, &["studio", "queue.json"]);
    match read_json_capped(&path, 1024 * 1024)? {
        None => Ok(None),
        Some(v) => {
            let (jobs, state) = if v.get("queue").is_some() {
                (
                    v["queue"].clone(),
                    v.get("state").cloned().unwrap_or_else(|| json!({})),
                )
            } else {
                (v, json!({}))
            };
            serde_json::from_value(jobs)
                .map(|q| Some((q, state)))
                .map_err(|_| ())
        }
    }
}

fn orchestration_run(admin: &AdminState) -> Result<Option<Value>, ()> {
    let path = data_path(admin, &["orchestration", "checkpoint.json"]);
    let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if !meta.is_file() || meta.len() > 4 * 1024 * 1024 {
        return Err(());
    }
    // Cache by (path, length, mtime) like the news store: dashboard
    // and pipeline polls must not reparse + reverify the checkpoint
    // on every request. A changed file re-reads immediately.
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0);
    let key = (path.display().to_string(), meta.len(), mtime);
    static CACHE: OnceLock<Mutex<Option<((String, u64, i128), Value)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, value)) = guard.as_ref().filter(|(k, _)| *k == key) {
            return Ok(Some(value.clone()));
        }
    }
    let checkpoint =
        unified_orchestration::checkpoint::Checkpoint::load_from(&path).map_err(|_| ())?;
    let integrity = checkpoint.verify_integrity();
    let mut counts = json!({"pending": 0, "running": 0, "done": 0, "failed": 0, "blocked": 0});
    for task in &checkpoint.tasks {
        let key = match task.status {
            unified_orchestration::TaskStatus::Pending => "pending",
            unified_orchestration::TaskStatus::Running => "running",
            unified_orchestration::TaskStatus::Done => "done",
            unified_orchestration::TaskStatus::Failed => "failed",
            unified_orchestration::TaskStatus::Blocked => "blocked",
        };
        let next = counts[key].as_u64().unwrap_or(0) + 1;
        counts[key] = json!(next);
    }
    let tasks: Vec<Value> = checkpoint
        .tasks
        .iter()
        .map(|t| {
            json!({
                "id": truncate_chars(&t.id, 120),
                "title": truncate_chars(&t.title, 200),
                "depends_on": t.depends_on.iter().take(50)
                    .map(|d| truncate_chars(d, 120)).collect::<Vec<_>>(),
                "status": serde_json::to_value(&t.status).unwrap_or(Value::Null),
                "result_preview": t.result.as_deref().map(|r| truncate_chars(r, 200)),
                "cause_code": t.cause_code,
            })
        })
        .collect();
    let value = json!({
        "id": format!("checkpoint-{}", checkpoint.generation),
        "saved_at_ms": checkpoint.saved_at_ms,
        "generation": checkpoint.generation,
        "integrity_ok": integrity.is_ok(),
        "task_counts": counts,
        "tasks": tasks,
    });
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((key, value.clone()));
    Ok(Some(value))
}

// --- router -----------------------------------------------------------------

pub(crate) fn route(
    method: &str,
    path: &str,
    query: &str,
    gw: &Gateway,
    cfg: &Config,
    admin: &AdminState,
) -> HttpReply {
    let started = std::time::Instant::now();
    let (status, ctype, mut headers, body) = route_inner(method, path, query, gw, cfg, admin);
    // Standard timing header so the frontend and perf probes can see
    // server cost without guessing (no data, just duration).
    headers.push((
        "Server-Timing".into(),
        format!("api;dur={:.2}", started.elapsed().as_secs_f64() * 1000.0),
    ));
    (status, ctype, headers, body)
}

fn route_inner(
    method: &str,
    path: &str,
    query: &str,
    gw: &Gateway,
    cfg: &Config,
    admin: &AdminState,
) -> HttpReply {
    if method != "GET" {
        return error_reply(
            405,
            "METHOD_NOT_ALLOWED",
            "screen APIs are read-only; use GET",
        );
    }
    if let Err(r) = validate_query_params(path, query) {
        return r;
    }
    let page = |query: &str| parse_page(query);
    match path {
        "/api/v1" => ok(json!({
            "tool": "unified",
            "version": "v0.1",
            "auth": "per-install admin token required (X-Unified-Token or Authorization: Bearer), loopback Host and Origin gates apply exactly as for /admin/*",
            "envelope": {"success": {"ok": true, "data": {}, "meta": {"version": "v0.1", "generated_at_ms": 0}},
                         "error": {"ok": false, "error": {"code": "CODE", "message": "text"}, "meta": {}}},
            "endpoints": ROUTES.iter().map(|(p, _, screen)| json!({
                "method": "GET", "path": p, "screen": screen,
            })).collect::<Vec<_>>(),
        })),
        "/api/v1/dashboard" => {
            let telegram = super::wave10::telegram_status_json(&admin.data_dir);
            let (projects, invalid_projects, projects_dir) = studio_projects(admin);
            let queue_summary = match studio_queue(admin) {
                Ok(Some((q, _))) => {
                    let (queued, running, done, failed) = q.summary();
                    let cancelled = q.jobs.iter().filter(|j| {
                        j.status == unified_media::studio_render::JobStatus::Cancelled
                    }).count();
                    json!({"available": true, "queued": queued, "running": running,
                           "done": done, "failed": failed, "cancelled": cancelled})
                }
                Ok(None) => json!({"available": false, "queued": 0, "running": 0,
                                   "done": 0, "failed": 0, "cancelled": 0}),
                Err(()) => json!({"available": false, "error": "queue file is corrupt"}),
            };
            let news = match news_db(admin) {
                Ok(db) => json!({"available": true, "articles": db.len(),
                                 "feeds_configured": cfg.news_feeds.len()}),
                Err(_) => json!({"available": false, "articles": 0,
                                 "feeds_configured": cfg.news_feeds.len()}),
            };
            let orchestration = match orchestration_run(admin) {
                Ok(Some(run)) => json!({"available": true,
                                        "task_counts": run["task_counts"],
                                        "saved_at_ms": run["saved_at_ms"]}),
                Ok(None) => json!({"available": false, "task_counts": null}),
                Err(()) => json!({"available": false, "error": "checkpoint is corrupt"}),
            };
            let mut data = light_status(cfg, admin);
            data["usage"] = admin.live.usage_json();
            data["cards"] = json!({
                "telegram": {
                    "token_configured": telegram["token_configured"],
                    "registered_chats": telegram["registered_chats"],
                    "open_report_cases": telegram["open_report_cases"],
                    "pending_scam_flags": telegram["pending_scam_flags"],
                },
                "news": news,
                "scanner": {
                    "checks": static_counts().scanner_checks,
                    "last_report_available":
                        data_path(admin, &["scanner", "last-report.json"]).is_file(),
                },
                "studio": {
                    "projects": projects.len(),
                    "invalid_project_files": invalid_projects,
                    "projects_dir_present": projects_dir,
                    "templates": static_counts().studio_templates,
                    "queue": queue_summary,
                },
                "orchestration": orchestration,
                "monitor": {"timeline": "/api/v1/monitor/timeline",
                            "issues": "/api/v1/monitor/issues"},
            });
            ok(data)
        }
        // Light status: same section facts as /admin/status without
        // its monitor-file line count, so the screen stays fast.
        "/api/v1/status" => ok(light_status(cfg, admin)),
        "/api/v1/models" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            let models = gw.models();
            let rows = models["data"].as_array().cloned().unwrap_or_default();
            let total = rows.len();
            let items = page_slice(&rows, &page).to_vec();
            ok_page(items, &page, total, json!({
                "providers_total": cfg.providers.len(),
                "providers_enabled": cfg.providers.iter().filter(|p| p.enabled).count(),
            }))
        }
        "/api/v1/providers" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            let rows = providers_json(cfg, gw);
            let total = rows.len();
            let items = page_slice(&rows, &page).to_vec();
            ok_page(items, &page, total, json!({
                "enabled": cfg.providers.iter().filter(|p| p.enabled).count(),
            }))
        }
        "/api/v1/usage" => {
            // Fast path: in-memory live totals + gateway snapshot only.
            // Ledger/monitor-file aggregates stay on /admin/usage and
            // /admin/ledger so this screen never scans files.
            let snapshot = gw.routing_snapshot();
            let gateway_usage: Vec<Value> = snapshot["providers"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .map(|r| json!({"provider": r["provider"], "usage": r["usage"]}))
                        .collect()
                })
                .unwrap_or_default();
            ok(json!({
                "scope": "this serve process since start; responses carrying a usage object only",
                "live": admin.live.usage_json(),
                "gateway_usage": gateway_usage,
                "providers": {"total": cfg.providers.len(),
                              "enabled": cfg.providers.iter().filter(|p| p.enabled).count()},
                "ledger_endpoint": "/admin/ledger",
            }))
        }
        "/api/v1/monitor/timeline" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            if page.offset + page.limit > 1000 {
                return error_reply(
                    400,
                    "WINDOW_TOO_LARGE",
                    "timeline window offset+limit must be at most 1000; filter by section for older events",
                );
            }
            let section = param(query, "section").filter(|s| {
                !s.is_empty()
                    && s.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            });
            if param(query, "section").is_some() && section.is_none() {
                return error_reply(400, "INVALID_QUERY", "section must be a plain token");
            }
            // Stream the file keeping only the newest offset+limit
            // matches: memory stays bounded however large it grows.
            let keep = page.offset + page.limit;
            let mut tail: std::collections::VecDeque<Value> = Default::default();
            let mut total = 0usize;
            let mut malformed = 0usize;
            if let Ok(file) = std::fs::File::open(admin.monitor_path()) {
                for line in std::io::BufReader::with_capacity(64 * 1024, file).lines() {
                    let Ok(line) = line else { break };
                    if line.trim().is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<Value>(&line) {
                        Ok(v) => {
                            if let Some(s) = &section {
                                if v.get("section").and_then(|x| x.as_str()) != Some(s) {
                                    continue;
                                }
                            }
                            total += 1;
                            // Redact only the returned page below,
                            // not every event in the file (wave 12).
                            tail.push_back(v);
                            while tail.len() > keep {
                                tail.pop_front();
                            }
                        }
                        Err(_) => malformed += 1,
                    }
                }
            }
            let mut newest: Vec<Value> = tail.into_iter().collect();
            newest.reverse();
            let items: Vec<Value> =
                page_slice(&newest, &page).iter().map(redact).collect();
            ok_page(items, &page, total, json!({
                "order": "newest_first",
                "section_filter": section,
                "malformed_lines": malformed,
            }))
        }
        "/api/v1/monitor/issues" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            let status_filter = param(query, "status").filter(|s| !s.is_empty());
            if let Some(s) = &status_filter {
                if !["open", "resolved", "ignored", "snoozed"].contains(&s.as_str()) {
                    return error_reply(
                        400,
                        "INVALID_QUERY",
                        "status must be one of: open, resolved, ignored, snoozed",
                    );
                }
            }
            let now_ms = unified_core::now_ms() as u64;
            match unified_core::monitor_issues::analyze_monitor_file(
                std::path::Path::new(&admin.monitor_path()),
                now_ms,
            ) {
                Ok(analysis) => {
                    let report = &analysis.report;
                    let filtered: Vec<_> = report
                        .issues
                        .iter()
                        .filter(|i| {
                            status_filter
                                .as_deref()
                                .map(|s| i.status.as_str() == s)
                                .unwrap_or(true)
                        })
                        .collect();
                    let total = filtered.len();
                    let items: Vec<Value> = page_slice(&filtered, &page)
                        .iter()
                        .map(|i| serde_json::to_value(i).unwrap_or_else(|_| json!({})))
                        .collect();
                    ok_page(items, &page, total, json!({
                        "counts": {
                            "open": report.open_count,
                            "resolved": report.resolved_count,
                            "ignored": report.ignored_count,
                            "snoozed": report.snoozed_count,
                            "regressed": report.regressed_count,
                        },
                        "total_events": report.total_events,
                        "error_events": report.error_events,
                        "malformed_lines": report.malformed_lines,
                        "truncated": report.truncated,
                    }))
                }
                Err(_) => error_reply(
                    503,
                    "MONITOR_ISSUES_UNAVAILABLE",
                    "monitor issues are unavailable",
                ),
            }
        }
        "/api/v1/telegram/status" => {
            // telegram_admin_json already carries the status fields;
            // bound the chat/case previews for the screen header (the
            // full review queue has its own paginated endpoint).
            let mut data = super::wave10::telegram_admin_json(&admin.data_dir);
            for key in ["chats", "cases"] {
                if let Some(rows) = data.get_mut(key).and_then(|v| v.as_array_mut()) {
                    rows.truncate(50);
                }
            }
            if data.get("store_error").map(|v| !v.is_null()).unwrap_or(false) {
                // The raw error contains a filesystem path; keep the
                // honest state, drop the detail.
                data["store_error"] = json!("telegram store is corrupt or unreadable");
            }
            if let Value::Object(map) = &mut data {
                map.remove("store_path");
                map.remove("review_items");
            }
            ok(data)
        }
        "/api/v1/telegram/review-queue" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            let admin_json = super::wave10::telegram_admin_json(&admin.data_dir);
            let empty: Vec<Value> = Vec::new();
            let rows = admin_json["review_items"].as_array().unwrap_or(&empty);
            let total = rows.len();
            let items = page_slice(rows, &page).to_vec();
            ok_page(items, &page, total, json!({
                "counts": {
                    "pending_scam_flags": admin_json["pending_scam_flags"],
                    "review_items": total,
                    "registered_chats": admin_json["registered_chats"],
                    "report_cases": admin_json["report_cases"],
                    "open_report_cases": admin_json["open_report_cases"],
                },
                "store_error": if admin_json["store_error"].is_null() {
                    Value::Null
                } else {
                    json!("telegram store is corrupt or unreadable")
                },
                "note": "ids, rules and score only; message text is never stored here and nothing auto-reports",
            }))
        }
        "/api/v1/telegram/dashboard" => ok(
            super::wave10::telegram_dashboard_json(&admin.data_dir)),
        "/api/v1/news/headlines" => news_page(admin, cfg, query, false),
        "/api/v1/news/search" => news_page(admin, cfg, query, true),
        _ if path.starts_with("/api/v1/news/") => match news_route(path, query, cfg, admin) {
            Some(reply) => reply,
            None => error_reply(404, "NO_API_ROUTE", "no such API route; index: GET /api/v1"),
        },
        "/api/v1/scanner/checks" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            let category = param(query, "category").filter(|s| !s.is_empty());
            let severity = param(query, "severity").filter(|s| !s.is_empty());
            if let Some(c) = &category {
                if !["headers", "tls", "dns", "ports", "cookies", "watch"]
                    .contains(&c.as_str())
                {
                    return error_reply(
                        400,
                        "INVALID_QUERY",
                        "category must be one of: headers, tls, dns, ports, cookies, watch",
                    );
                }
            }
            if let Some(s) = &severity {
                if !["info", "low", "medium", "high"].contains(&s.as_str()) {
                    return error_reply(
                        400,
                        "INVALID_QUERY",
                        "severity must be one of: info, low, medium, high",
                    );
                }
            }
            let filtered: Vec<_> = unified_scanner::catalog::CATALOG
                .iter()
                .filter(|c| {
                    category
                        .as_deref()
                        .map(|want| c.category.label_en() == want)
                        .unwrap_or(true)
                })
                .filter(|c| {
                    severity
                        .as_deref()
                        .map(|want| c.default_severity.label_en() == want)
                        .unwrap_or(true)
                })
                .collect();
            let total = filtered.len();
            let items: Vec<Value> = page_slice(&filtered, &page)
                .iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "category": c.category.label_en(),
                        "default_severity": c.default_severity.label_en(),
                        "base_confidence": c.base_confidence,
                        "title": c.title_en,
                        "remediation": c.remediation_en,
                        "mr_scanner_plugin": c.mr_scanner_plugin,
                    })
                })
                .collect();
            ok_page(items, &page, total, json!({
                "catalog_total": static_counts().scanner_checks,
                "suite_schema": "unified-scanner-suite/1",
                "registry_coverage": unified_scanner::registry::registry_coverage(),
                "options": unified_scanner::suite::options_inventory(),
                "agent_scenarios": unified_scanner::suite::agent_tool_scenarios(),
            }))
        }
        "/api/v1/scanner/last-report" => {
            let path = data_path(admin, &["scanner", "last-report.json"]);
            match read_json_capped(&path, 1024 * 1024) {
                Ok(None) => ok(json!({
                    "available": false,
                    "report": null,
                    "note": "no scanner report has been saved yet (expected at data_dir/scanner/last-report.json)",
                })),
                Ok(Some(mut report)) => {
                    // Bound nested arrays so one report cannot produce
                    // an unbounded response.
                    let mut truncated = false;
                    for key in ["findings", "ports", "resolved"] {
                        if let Some(rows) = report.get_mut(key).and_then(|v| v.as_array_mut()) {
                            if rows.len() > 100 {
                                rows.truncate(100);
                                truncated = true;
                            }
                        }
                    }
                    ok(json!({"available": true, "truncated": truncated, "report": report}))
                }
                Err(()) => error_reply(
                    503,
                    "SCANNER_REPORT_UNAVAILABLE",
                    "saved scanner report is corrupt or too large",
                ),
            }
        }
        "/api/v1/studio/projects" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            let (rows, invalid, dir_present) = studio_projects(admin);
            let total = rows.len();
            let items = page_slice(&rows, &page).to_vec();
            ok_page(items, &page, total, json!({
                "available": dir_present,
                "invalid_project_files": invalid,
                "note": "projects are read from data_dir/studio/projects/*.json (StudioProject shape); narration text is not included in list responses",
            }))
        }
        "/api/v1/studio/templates" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            let q = param(query, "q").unwrap_or_default();
            if q.chars().count() > 200 {
                return error_reply(400, "INVALID_QUERY", "q must be at most 200 characters");
            }
            let category = param(query, "category").filter(|s| !s.is_empty());
            let found = unified_media::studio_gallery::search_gallery(
                &q, category.as_deref());
            let total = found.len();
            let items: Vec<Value> = page_slice(&found, &page)
                .iter()
                .map(|t| serde_json::to_value(t).unwrap_or_else(|_| json!({})))
                .collect();
            let presets: Vec<Value> = unified_media::studio_render::all_presets()
                .iter()
                .map(|p| serde_json::to_value(p).unwrap_or_else(|_| json!({})))
                .collect();
            ok_page(items, &page, total, json!({
                "presets": presets,
                "categories": unified_media::studio_gallery::gallery_categories(),
            }))
        }
        "/api/v1/studio/queue" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            match studio_queue(admin) {
                Ok(None) => ok_page(Vec::new(), &page, 0, json!({
                    "available": false,
                    "counts": {"queued": 0, "running": 0, "done": 0,
                               "failed": 0, "cancelled": 0},
                    "note": "no render queue has been saved yet (expected at data_dir/studio/queue.json)",
                })),
                Ok(Some((queue, state))) => {
                    let (queued, running, done, failed) = queue.summary();
                    let cancelled = queue.jobs.iter().filter(|j| {
                        j.status == unified_media::studio_render::JobStatus::Cancelled
                    }).count();
                    let total = queue.jobs.len();
                    let rows: Vec<Value> = page_slice(&queue.jobs, &page)
                        .iter()
                        .map(|job| {
                            let error = match &job.status {
                                unified_media::studio_render::JobStatus::Failed {
                                    message,
                                } => Some(truncate_chars(message, 200)),
                                _ => None,
                            };
                            let job_state = &state[&job.id];
                            json!({
                                "id": truncate_chars(&job.id, 120),
                                "project_name": truncate_chars(&job.project_name, 120),
                                "preset_id": job.preset_id,
                                "template_id": job_state["template_id"],
                                "output_file": basename(&job.output_path),
                                "priority": job.priority,
                                "status": job.status.id(),
                                "progress_percent": job_state["progress_percent"],
                                "stage": job_state["stage"],
                                "error": error,
                            })
                        })
                        .collect();
                    ok_page(rows, &page, total, json!({
                        "available": true,
                        "counts": {"queued": queued, "running": running,
                                   "done": done, "failed": failed,
                                   "cancelled": cancelled},
                    }))
                }
                Err(()) => error_reply(
                    503,
                    "STUDIO_QUEUE_UNAVAILABLE",
                    "saved render queue is corrupt or too large",
                ),
            }
        }
        "/api/v1/orchestration/runs" => {
            let page = match page(query) { Ok(p) => p, Err(r) => return r };
            match orchestration_run(admin) {
                Ok(None) => ok_page(Vec::new(), &page, 0, json!({
                    "available": false,
                    "run": null,
                    "note": "no orchestration checkpoint has been saved yet (expected at data_dir/orchestration/checkpoint.json); items would be its tasks",
                })),
                Ok(Some(run)) => {
                    let tasks = run["tasks"].as_array().cloned().unwrap_or_default();
                    let total = tasks.len();
                    let items = page_slice(&tasks, &page).to_vec();
                    let mut summary = run.clone();
                    if let Value::Object(map) = &mut summary {
                        map.remove("tasks");
                    }
                    ok_page(items, &page, total, json!({
                        "available": true,
                        "run": summary,
                        "note": "items are the saved checkpoint tasks; result text is preview-truncated",
                    }))
                }
                Err(()) => error_reply(
                    503,
                    "ORCHESTRATION_CHECKPOINT_UNAVAILABLE",
                    "saved orchestration checkpoint is corrupt or too large",
                ),
            }
        }
        _ => error_reply(
            404,
            "NO_API_ROUTE",
            "no such API route; index: GET /api/v1",
        ),
    }
}


// --- wave 20: news reader/PWA + mobile API in the unified binary --------
// Public reader surface (no admin token: it carries only public news
// data and push registration for the caller's own device), still behind
// the loopback Host + cross-site Origin gate in main.rs. Web-push
// subscriptions persist owner-only under the data dir; FCM
// registrations are process-local (no persistence shape in the news
// crate yet) and are labelled as such in bootstrap via push status.

pub(crate) fn is_news_public_path(path: &str) -> bool {
    path == "/reader" || path.starts_with("/reader/")
        || path.starts_with("/v1/mobile/")
}

fn news_push_registries(
    admin: &AdminState,
) -> Result<(unified_news::webpush::WebPushRegistry,
             std::sync::MutexGuard<'static, unified_news::api::PushRegistry>),
            HttpReply> {
    static FCM: OnceLock<Mutex<unified_news::api::PushRegistry>> = OnceLock::new();
    let path = data_path(admin, &["news-webpush.json"]);
    let webpush = match std::fs::read_to_string(&path) {
        Ok(text) if text.len() <= 4 * 1024 * 1024 =>
            unified_news::webpush::WebPushRegistry::from_json(&text)
                .map_err(|_| error_reply(503, "NEWS_PUSH_STORE_UNAVAILABLE",
                    "web-push subscription store is corrupt; refusing to overwrite it"))?,
        Ok(_) => return Err(error_reply(503, "NEWS_PUSH_STORE_UNAVAILABLE",
            "web-push subscription store exceeds the 4 MiB cap")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound =>
            unified_news::webpush::WebPushRegistry::new(),
        Err(_) => return Err(error_reply(503, "NEWS_PUSH_STORE_UNAVAILABLE",
            "web-push subscription store is unreadable")),
    };
    let fcm = FCM.get_or_init(|| Mutex::new(unified_news::api::PushRegistry::new()))
        .lock().unwrap_or_else(|e| e.into_inner());
    Ok((webpush, fcm))
}

fn save_webpush(admin: &AdminState,
                registry: &unified_news::webpush::WebPushRegistry)
    -> Result<(), HttpReply> {
    let text = registry.to_json().map_err(|_| error_reply(
        503, "NEWS_PUSH_STORE_UNAVAILABLE", "web-push store encode failed"))?;
    let dir = std::path::PathBuf::from(&admin.data_dir);
    std::fs::create_dir_all(&dir).map_err(|_| error_reply(
        503, "NEWS_PUSH_STORE_UNAVAILABLE", "data dir is not writable"))?;
    let tmp = dir.join(format!(
        ".news-webpush.json.tmp-{}-{}",
        std::process::id(),
        crate::next_tmp_seq()
    ));
    {
        use std::io::Write as _;
        let mut f = std::fs::File::create(&tmp).map_err(|_| error_reply(
            503, "NEWS_PUSH_STORE_UNAVAILABLE", "web-push store write failed"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        f.write_all(text.as_bytes()).map_err(|_| error_reply(
            503, "NEWS_PUSH_STORE_UNAVAILABLE", "web-push store write failed"))?;
    }
    crate::rename_replace(&tmp, &data_path(admin, &["news-webpush.json"]))
        .map_err(|_| {
            let _ = std::fs::remove_file(&tmp);
            error_reply(503, "NEWS_PUSH_STORE_UNAVAILABLE",
                "web-push store replace failed")
        })
}


/// POST /reader/settings: strict JSON patch over persisted reader
/// settings, validated by the news crate (normalize + validate in
/// `update_persisted`); unknown/wrong-typed fields are 400s.
fn reader_settings_update(path: &std::path::Path, body: &Value) -> HttpReply {
    let Some(obj) = body.as_object() else {
        return error_reply(400, "INVALID_BODY",
            "reader settings body must be a JSON object");
    };
    for key in obj.keys() {
        if !matches!(key.as_str(), "language" | "theme" | "textScale"
            | "text_scale" | "dataSaver" | "data_saver"
            | "cacheBudgetMb" | "cache_budget_mb" | "serverUrl"
            | "server_url" | "topics" | "followedProvince"
            | "followed_province")
        {
            return error_reply(400, "INVALID_BODY",
                "unknown reader settings field");
        }
    }
    let get_str = |keys: &[&str]| -> Result<Option<Option<String>>, HttpReply> {
        for key in keys {
            if let Some(v) = obj.get(*key) {
                return match v {
                    Value::Null => Ok(Some(None)),
                    Value::String(t) if t.chars().count() <= 2048 =>
                        Ok(Some(Some(t.clone()))),
                    _ => Err(error_reply(400, "INVALID_BODY",
                        "reader settings string field is invalid")),
                };
            }
        }
        Ok(None)
    };
    let language = match get_str(&["language"]) { Ok(v) => v, Err(r) => return r };
    let theme = match get_str(&["theme"]) { Ok(v) => v, Err(r) => return r };
    let server_url = match get_str(&["serverUrl", "server_url"]) {
        Ok(v) => v, Err(r) => return r };
    let province = match get_str(&["followedProvince", "followed_province"]) {
        Ok(v) => v, Err(r) => return r };
    let text_scale = match obj.get("textScale").or_else(|| obj.get("text_scale")) {
        None => None,
        Some(v) => match v.as_f64().filter(|n| (0.8..=1.6).contains(n)) {
            Some(n) => Some(n),
            None => return error_reply(400, "INVALID_BODY",
                "textScale must be a number 0.8..=1.6"),
        },
    };
    let data_saver = match obj.get("dataSaver").or_else(|| obj.get("data_saver")) {
        None => None,
        Some(v) => match v.as_bool() {
            Some(b) => Some(b),
            None => return error_reply(400, "INVALID_BODY",
                "dataSaver must be a boolean"),
        },
    };
    let cache_mb = match obj.get("cacheBudgetMb")
        .or_else(|| obj.get("cache_budget_mb"))
    {
        None => None,
        Some(v) => match v.as_u64().filter(|n| *n <= 1024) {
            Some(n) => Some(n),
            None => return error_reply(400, "INVALID_BODY",
                "cacheBudgetMb must be an integer 0..=1024"),
        },
    };
    let topics = match obj.get("topics") {
        None => None,
        Some(Value::Array(items)) if items.len() <= 32 => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item.as_str().filter(|t| t.chars().count() <= 64) {
                    Some(t) => out.push(t.to_string()),
                    None => return error_reply(400, "INVALID_BODY",
                        "topics must be strings of at most 64 characters"),
                }
            }
            Some(out)
        }
        Some(_) => return error_reply(400, "INVALID_BODY",
            "topics must be an array of at most 32 strings"),
    };
    let updated = unified_news::console::ReaderState::update_persisted(
        path, |state| {
            if let Some(Some(v)) = &language { state.settings.language = v.clone(); }
            if let Some(Some(v)) = &theme { state.settings.theme = v.clone(); }
            if let Some(v) = &server_url { state.settings.server_url = v.clone(); }
            if let Some(v) = &province {
                state.settings.followed_province = v.clone();
            }
            if let Some(n) = text_scale { state.settings.text_scale = n; }
            if let Some(b) = data_saver { state.settings.data_saver = b; }
            if let Some(n) = cache_mb {
                state.settings.cache_budget_bytes = n * 1024 * 1024;
            }
            if let Some(t) = &topics { state.settings.topics = t.clone(); }
            state.onboarded = true;
            Ok(())
        });
    match updated {
        Ok((state, ())) => ok(json!({
            "settings": {
                "language": state.settings.language,
                "theme": state.settings.theme,
                "textScale": state.settings.text_scale,
                "dataSaver": state.settings.data_saver,
                "cacheBudgetMb": state.settings.cache_budget_bytes / (1024 * 1024),
                "serverUrl": state.settings.server_url,
                "topics": state.settings.topics,
                "followedProvince": state.settings.followed_province,
            },
            "persisted": true,
        })),
        Err(e) => error_reply(422, "READER_SETTINGS_INVALID", &e),
    }
}

/// POST /reader/saved {article_id}: toggle a saved story in the
/// persisted reader state.
fn reader_saved_toggle(path: &std::path::Path, body: &Value) -> HttpReply {
    let Some(obj) = body.as_object() else {
        return error_reply(400, "INVALID_BODY",
            "saved body must be a JSON object");
    };
    if obj.keys().any(|k| k != "article_id" && k != "articleId") {
        return error_reply(400, "INVALID_BODY", "unknown saved field");
    }
    let Some(id) = obj.get("article_id").or_else(|| obj.get("articleId"))
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty() && t.chars().count() <= 200)
    else {
        return error_reply(400, "INVALID_BODY",
            "article_id is required (at most 200 characters)");
    };
    let id = id.to_string();
    match unified_news::console::ReaderState::update_persisted(
        path, |state| Ok(state.toggle_saved(&id)))
    {
        Ok((state, saved)) => ok(json!({
            "article_id": id, "saved": saved,
            "saved_count": state.saved_ids.len(), "persisted": true,
        })),
        Err(_) => error_reply(503, "READER_STATE_UNAVAILABLE",
            "persisted reader state is corrupt or unreadable"),
    }
}

pub(crate) fn news_public_route(
    method: &str,
    path: &str,
    query: &str,
    body: &Value,
    if_none_match: Option<&str>,
    admin: &AdminState,
) -> Option<HttpReply> {
    if !is_news_public_path(path) {
        return None;
    }
    // PWA assets first (manifest/service worker/push client/offline/icon).
    if path.starts_with("/reader/") {
        if let Some(asset) = unified_news::pwa::pwa_asset(path, &[]) {
            if method != "GET" {
                return Some(error_reply(405, "METHOD_NOT_ALLOWED",
                    "reader assets are read-only"));
            }
            return Some((200, asset.content_type.to_string(), vec![
                ("Cache-Control".into(), asset.cache_control.to_string()),
                ("X-Content-Type-Options".into(), "nosniff".into()),
            ], asset.body));
        }
    }
    let db = match news_db(admin) {
        Ok(db) => db,
        Err(r) => return Some(r),
    };
    if path == "/reader" || path.starts_with("/reader/") {
        // Wave 21 reader settings wiring: persisted ReaderState
        // (data_dir/news-reader.json) instead of a fresh default on
        // every render, so language/theme/saved stories survive.
        let reader_path = data_path(admin, &["news-reader.json"]);
        if method == "POST"
            && matches!(path, "/reader/settings" | "/reader/settings/")
        {
            return Some(reader_settings_update(&reader_path, body));
        }
        if method == "POST"
            && matches!(path, "/reader/saved" | "/reader/saved/")
        {
            return Some(reader_saved_toggle(&reader_path, body));
        }
        if method != "GET" {
            return Some(error_reply(405, "METHOD_NOT_ALLOWED",
                "reader pages are read-only (POST /reader/settings and /reader/saved update local reader state)"));
        }
        let raw = if query.is_empty() {
            path.to_string()
        } else {
            format!("{path}?{query}")
        };
        let route = match unified_news::console::parse_reader_route(&raw) {
            Ok(r) => r,
            Err(e) => return Some(error_reply(e.status, e.code, &e.message)),
        };
        let pack = unified_news::bundled::bundled_pack();
        let state = match unified_news::console::ReaderState::load_from_path(
            &reader_path)
        {
            Ok(state) => state,
            Err(_) => return Some(error_reply(
                503, "READER_STATE_UNAVAILABLE",
                "persisted reader state is corrupt or unreadable; it is never silently reset")),
        };
        // Search is wired here (unfiltered by settings language,
        // working GET form); other sections render in the news
        // crate as before.
        if let unified_news::console::ReaderRoute::Search(q) = &route {
            return Some((200, "text/html; charset=utf-8".to_string(),
                vec![
                    ("Cache-Control".into(), "no-store".into()),
                    ("X-Content-Type-Options".into(), "nosniff".into()),
                    ("Referrer-Policy".into(), "no-referrer".into()),
                ], reader_search_html(&db, q)));
        }
        return Some(match unified_news::console::render_reader_html(
            &db, &pack, &state, &route, unified_core::now_ms()) {
            Ok(html) => (200, "text/html; charset=utf-8".to_string(), vec![
                ("Cache-Control".into(), "no-store".into()),
                ("X-Content-Type-Options".into(), "nosniff".into()),
                ("Referrer-Policy".into(), "no-referrer".into()),
            ], html),
            Err(e) => error_reply(e.status, e.code, &e.message),
        });
    }
    // /v1/mobile/* dispatcher (news crate owns every decision).
    let env_pairs: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| matches!(k.as_str(),
            "NEWS_VAPID_PRIVATE_KEY_PKCS8" | "NEWS_VAPID_SUBJECT"
            | "FCM_SERVICE_ACCOUNT_JSON" | "FCM_PROJECT_ID"
            | "FCM_CLIENT_EMAIL" | "FCM_PRIVATE_KEY"))
        .collect();
    let refs: Vec<(&str, &str)> = env_pairs.iter()
        .map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let vapid = match unified_news::webpush::VapidKeys::from_env_map(refs.iter().copied()) {
        Ok(v) => v,
        Err(e) => return Some(error_reply(503, "NEWS_PUSH_MISCONFIGURED", &e)),
    };
    let fcm_configured = match unified_news::fcm::FcmCredentials::from_env_map(
        refs.iter().copied()) {
        Ok(v) => v.is_some(),
        Err(e) => return Some(error_reply(503, "NEWS_PUSH_MISCONFIGURED", &e)),
    };
    let pack = unified_news::bundled::bundled_pack();
    let api = unified_news::mobile::MobileApi {
        vapid_public_key: vapid.as_ref().map(|v| v.public_key_b64url()),
        fcm_configured,
        feed_pack_version: None,
        feed_count: pack.feeds.len(),
    };
    let (mut webpush, mut fcm) = match news_push_registries(admin) {
        Ok(pair) => pair,
        Err(r) => return Some(r),
    };
    let raw_path = if query.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{query}")
    };
    let headers: Vec<(String, String)> = if_none_match
        .map(|v| vec![("If-None-Match".to_string(), v.to_string())])
        .unwrap_or_default();
    let body_bytes = if matches!(method, "POST" | "DELETE" | "PUT") {
        serde_json::to_vec(body).ok()
    } else {
        None
    };
    let request_id = format!("news-{}", unified_core::now_ms());
    let resp = api.handle(&db, &mut webpush, &mut fcm, method, &raw_path,
        &headers, body_bytes.as_deref(), unified_core::now_ms(), &request_id);
    if matches!(method, "POST" | "DELETE") && resp.status < 300 {
        if let Err(r) = save_webpush(admin, &webpush) {
            return Some(r);
        }
    }
    let payload = if resp.status == 304 {
        String::new()
    } else {
        resp.body.to_string()
    };
    Some((resp.status, "application/json; charset=utf-8".to_string(),
          resp.headers, payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_and_pagination_validation() {
        assert!(is_api_path("/api/v1"));
        assert!(is_api_path("/api/v1/models"));
        assert!(!is_api_path("/api/v10/models"));
        assert!(!is_api_path("/admin/status"));
        assert_eq!(route_template("/api/v1/models"), Some("/api/v1/models"));
        assert_eq!(
            route_template("/api/v1/secret-token-in-path"),
            Some("/api/v1/<unknown>")
        );
        assert_eq!(route_template("/admin/status"), None);
        let (op, section, kind) = monitor_taxonomy("/api/v1/news/search");
        assert_eq!(op, "api_news_search");
        assert_eq!(section.as_str(), "news");
        assert_eq!(kind, EventKind::News);
        assert_eq!(
            monitor_taxonomy("/api/v1/nope").0,
            "api_unknown_route"
        );
        assert!(parse_page("limit=0").is_err());
        assert!(parse_page("limit=201").is_err());
        assert!(parse_page("limit=abc").is_err());
        assert!(parse_page("offset=-1").is_err());
        // Bug hunt 2026-12-26: malformed percent-encoding, duplicate
        // keys, and over-long queries used to fall back to the
        // defaults silently instead of the documented 400.
        assert!(parse_page("limit=%zz").is_err());
        assert!(parse_page("limit=1&limit=2").is_err());
        assert!(parse_page("offset=1&offset=2").is_err());
        assert!(parse_page(&format!("limit=1&pad={}", "x".repeat(5000))).is_err());
        let page = parse_page("limit=2&offset=1").unwrap();
        assert_eq!((page.limit, page.offset), (2, 1));
        assert_eq!(param("q=hello%20world+x", "q").as_deref(), Some("hello world x"));
        assert_eq!(param("q=%zz", "q"), None);
        let (code, _, _, body) = error_reply(400, "INVALID_QUERY", "bad query");
        assert_eq!(code, 400);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["ok"], false);
        assert_eq!(v["error"]["code"], "INVALID_QUERY");
        assert_eq!(v["meta"]["version"], "v0.1");
    }

    #[test]
    fn wave21_reader_search_and_source_stored_counts() {
        // English story, default reader language fa: search must
        // still find it (explicit q is not language-filtered),
        // and the form must submit q via GET.
        let dir = std::env::temp_dir().join(format!(
            "unified-reader-search-{}-{}", std::process::id(),
            unified_core::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("news.jsonl");
        let pack = unified_news::bundled::bundled_pack();
        let feed = &pack.feeds[0];
        // Legacy shape: source_name is the feed URL, not the
        // bundled title (the "0 stored" verify defect).
        let meta = unified_news::store::FeedMeta {
            source_name: feed.xml_url.clone(),
            feed_url: feed.xml_url.clone(),
            ..Default::default()
        };
        let xml = "<rss version=\"2.0\"><channel><title>T</title>            <item><title>Kabul bakery opens in Shar-e Naw</title>            <link>https://example.com/bakery</link>            <description>Fresh bread</description></item>            </channel></rss>";
        unified_news::pipeline::ingest_xml_to_store_path(
            &store, xml, &meta).unwrap();
        let db = unified_news::store::NewsDb::open(&store).unwrap();
        let html = reader_search_html(&db, "Kabul");
        assert!(html.contains("Kabul bakery opens"), "{html}");
        assert!(html.contains(
            "method=\"get\" action=\"/reader/search\""));
        assert!(html.contains("name=\"q\" value=\"Kabul\""));
        assert!(!html.contains("No stories yet"), "{html}");
        let empty = reader_search_html(&db, "zzzznope");
        assert!(empty.contains("No stories match"), "{empty}");
        // Stored count for the bundled source counts the legacy
        // URL-named story; no duplicate URL source row.
        let v = news_sources_payload(&db);
        assert_eq!(v["stored_total"], json!(1));
        let items = v["items"].as_array().unwrap();
        let bundled = items.iter()
            .find(|i| i["name"] == json!(feed.title)).unwrap();
        assert_eq!(bundled["articleCount"], json!(1), "{v}");
        assert_eq!(bundled["stored_count"], json!(1));
        assert!(!items.iter().any(
            |i| i["name"] == json!(feed.xml_url)), "{v}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave21_reader_settings_persist_and_validate() {
        let dir = std::env::temp_dir().join(format!(
            "unified-reader-test-{}-{}", std::process::id(),
            unified_core::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("news-reader.json");
        let (code, _, _, body) = reader_settings_update(&path, &json!({
            "language": "en", "theme": "dark", "textScale": 1.2,
            "dataSaver": true, "cacheBudgetMb": 25 }));
        assert_eq!(code, 200, "{body}");
        let state = unified_news::console::ReaderState::load_from_path(&path)
            .unwrap();
        assert_eq!(state.settings.language, "en");
        assert_eq!(state.settings.theme, "dark");
        assert!(state.settings.data_saver);
        // Strict: unknown field and bad values are 400s, file intact.
        assert_eq!(reader_settings_update(&path,
            &json!({"bogus": 1})).0, 400);
        assert_eq!(reader_settings_update(&path,
            &json!({"textScale": 9})).0, 400);
        assert_eq!(reader_settings_update(&path,
            &json!({"language": "xx"})).0, 422);
        let (code, _, _, body) = reader_saved_toggle(&path,
            &json!({"article_id": "a1"}));
        assert_eq!(code, 200, "{body}");
        assert!(body.contains("\"saved\":true"), "{body}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scrub_and_ci_search_stay_exact() {
        assert!(contains_ascii_ci("Title TOKEN=abc", "token="));
        assert!(!contains_ascii_ci("tokenize", "token="));
        assert!(!contains_ascii_ci("ab", "abc"));
        let v = scrub_value(&json!({
            "note": "see Token=abc123 end",
            "link": "HTTPS://user:pass@example.com/x?y=1",
            "token_configured": true,
            "plain": "Kabul bakery"
        }));
        assert_eq!(v["token_configured"], true);
        assert_eq!(v["plain"], "Kabul bakery");
        assert!(!v["note"].as_str().unwrap().contains("abc123"));
        assert!(!v["link"].as_str().unwrap().contains("pass"));
        // Spaced/colon secret forms must reach the redactor too.
        for note in [
            "Authorization: Bearer hunter2value",
            "Cookie: session=hunter2value; theme=dark",
            "x-api-key: hunter2value",
            "\"api_key\": \"hunter2value\"",
            "password: hunter2value",
        ] {
            let v = scrub_value(&json!({ "note": note }));
            assert!(!v["note"].as_str().unwrap().contains("hunter2value"),
                "leaked: {note} -> {v}");
        }
        // Static counts are stable across calls (cached once).
        assert_eq!(static_counts().scanner_checks, static_counts().scanner_checks);
        assert!(static_counts().scanner_checks > 0);
    }

    #[test]
    fn wave17_news_route_templates_and_taxonomy() {
        assert!(route_matches("/api/v1/news/articles/{id}", "/api/v1/news/articles/abc"));
        assert!(!route_matches("/api/v1/news/articles/{id}", "/api/v1/news/articles/"));
        assert!(!route_matches(
            "/api/v1/news/articles/{id}",
            "/api/v1/news/articles/abc/related"
        ));
        assert_eq!(
            route_template("/api/v1/news/articles/abc"),
            Some("/api/v1/news/articles/{id}")
        );
        assert_eq!(
            monitor_taxonomy("/api/v1/news/articles/abc/related").0,
            "api_news_article_related"
        );
        assert_eq!(monitor_taxonomy("/api/v1/news/dashboard").1.as_str(), "news");
        assert_eq!(
            route_id("/api/v1/news/clusters/{id}", "/api/v1/news/clusters/c%201").as_deref(),
            Some("c 1")
        );
    }

    #[test]
    fn every_route_has_unique_operation() {
        let mut ops: Vec<&str> = ROUTES.iter().map(|(_, op, _)| *op).collect();
        ops.sort();
        ops.dedup();
        assert_eq!(ops.len(), ROUTES.len());
        assert_eq!(ROUTES.len(), 35);
    }

    #[test]
    fn lane_d_api_unknown_query_params_rejected() {
        // Every declared route has an allowlist (templates included).
        for (template, _, _) in ROUTES {
            let sample = template.replace("{id}", "abc");
            assert!(allowed_query_params(&sample).is_some(),
                "no query allowlist for {template}");
        }
        // Unknown parameters are a 400, on list and non-list routes.
        for (path, query) in [
            ("/api/v1/status", "bogus=1"),
            ("/api/v1/status", "limit=1"),
            ("/api/v1/models", "limit=1&bogus=2"),
            ("/api/v1/news/search", "q=kabul&bogus=1"),
            ("/api/v1/news/articles/abc", "bogus=1"),
            ("/api/v1/scanner/checks", "category=headers&bogus=1"),
            // Percent-encoded spelling of a declared name: handlers
            // read raw names, so this must not be silently ignored.
            ("/api/v1/models", "%6cimit=1"),
            // Bare key with no value.
            ("/api/v1/models", "limit"),
            ("/api/v1/models", "=1"),
        ] {
            let err = validate_query_params(path, query).unwrap_err();
            assert_eq!(err.0, 400, "{path}?{query}");
            assert!(err.3.contains("INVALID_QUERY"), "{}", err.3);
            assert!(!err.3.contains("bogus"), "key echoed: {}", err.3);
        }
        // Declared parameters still pass, empty query passes, and an
        // unknown route is left to the router's 404.
        for (path, query) in [
            ("/api/v1/status", ""),
            ("/api/v1/models", "limit=1&offset=0"),
            ("/api/v1/news/search", "q=kabul&category=x&language=en"),
            ("/api/v1/news/articles", "sort=newest&breaking=1&cursor=abc"),
            ("/api/v1/news/feeds", "q=x&sourceType=rss&categoryKey=y"),
            ("/api/v1/monitor/timeline", "section=news&limit=5"),
            ("/api/v1/nope", "bogus=1"),
        ] {
            assert!(validate_query_params(path, query).is_ok(),
                "{path}?{query}");
        }
    }
}
