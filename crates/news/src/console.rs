//! Wave-18 editorial console + Android-equivalent web reader.
//!
//! Closes the top traceability gaps that live in this crate:
//! console views (dashboard/feeds/articles/imports/push/waves/
//! audit/reference/users), the mutation dispatcher behind them
//! (role-checked, audited, fail-closed), the admin user store, and
//! a web reader that carries the Android reader's capabilities as a
//! summarized equivalent (onboarding, bottom-nav sections, article
//! reader, saved/offline, search + recents, provinces/sources,
//! notifications, settings, sync plan, deep links, installable PWA
//! manifest/service worker). It is honestly *not* an APK and FCM
//! delivery still needs credentials/Android; everything else is
//! here as pure functions the transport layer only serves.
//!
//! English UI only. Persian/Pashto article text is data: rendered
//! escaped with `dir="auto"` and a `lang` attribute, never as UI
//! strings. No script injection: every interpolated value is HTML-
//! escaped and only http/https links are emitted.

use crate::admin::{
    activation_plan, activation_waves, can, dashboard, list_feeds, prometheus_metrics,
    reference, remove_feed, sources_registry, update_feed, AuditEntry, AuditLog, FeedPatch,
    ImportHistory, PushLedger, PushSendRequest, SessionClaims, ROLES,
};
use crate::api::{
    article_json, categories, create_article, delete_article, editorial_duplicate_check,
    home_with_topics, merge_clusters, notifications, opml_export,
    provinces, review_article, review_articles_bulk, review_queue, search_articles_ranked,
    split_article_cluster, update_article, ApiError, ArticleCreateRequest, ArticlePatchRequest,
    PushRegistry,
};
use crate::normalize::sha256_hex;
use crate::opml::{FeedPack, FeedSource};
use crate::pipeline::FeedState;
use crate::store::NewsDb;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// HTML helpers
// ---------------------------------------------------------------------------

pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Only http/https URLs are ever emitted as links (no `javascript:`,
/// no credential-bearing URLs).
pub fn safe_url(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty()
        || authority.contains('@')
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    Some(url.to_string())
}

fn vtext(value: &Value) -> String {
    match value {
        Value::String(s) => escape_html(s),
        Value::Null => "-".into(),
        Value::Bool(b) => if *b { "yes" } else { "no" }.into(),
        other => escape_html(&other.to_string()),
    }
}

const PAGE_CSS: &str = "body{font-family:system-ui,sans-serif;margin:1rem;max-width:64rem}\
.card{border:1px solid #8884;border-radius:.5rem;padding:.75rem;margin:.5rem 0}\
nav a{margin-right:.75rem}table{border-collapse:collapse}\
td,th{border:1px solid #8884;padding:.3rem .6rem;text-align:left}\
.badge{font-weight:700}.muted{opacity:.75}img{max-width:100%;height:auto}";

fn page(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{}</title><style>{PAGE_CSS}</style></head><body>{body}</body></html>",
        escape_html(title)
    )
}

/// Reader page shell (wave 20): unlike the console, reader pages
/// are the installable PWA — manifest link, theme colour, icon and
/// the push client (which registers the service worker) must be in
/// every page or install/push silently never happens.
fn reader_page(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"theme-color\" content=\"#111111\">\
         <link rel=\"manifest\" href=\"/reader/manifest.webmanifest\">\
         <link rel=\"icon\" href=\"/reader/icon.svg\" type=\"image/svg+xml\">\
         <title>{}</title><style>{PAGE_CSS}</style>\
         <script src=\"/reader/push-client.js\" defer></script></head>\
         <body>{body}</body></html>",
        escape_html(title)
    )
}

// ---------------------------------------------------------------------------
// Admin user store (traceability 3.14)
// ---------------------------------------------------------------------------

const PASSWORD_ITERATIONS: u32 = 20_000;

fn password_hash(salt: &str, password: &str) -> String {
    // Salted iterated SHA-256 (the crate's own SHA-256; no new dep).
    // Honest note: a memory-hard KDF (argon2/bcrypt) would be
    // stronger; the stored format is versioned so it can migrate.
    let mut material = format!("v1:{salt}:{password}");
    for _ in 0..PASSWORD_ITERATIONS {
        material = sha256_hex(material.as_bytes());
    }
    material
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AdminUser {
    pub username: String,
    pub role: String,
    pub disabled: bool,
    pub created_ms: u128,
    pub updated_ms: u128,
    // Hash material only; never rendered by `list`.
    salt: String,
    password_hash: String,
}

/// Admin users with salted iterated password hashes. Passwords are
/// never stored, logged or returned; `list` exposes no hash/salt.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AdminUserStore {
    pub users: Vec<AdminUser>,
}

impl AdminUserStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn salt_for(username: &str, now_ms: u128) -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        sha256_hex(format!("{username}:{now_ms}:{nanos}:{}", std::process::id()).as_bytes())
            [..32]
            .to_string()
    }

    /// Create or replace one user (Go seed/upsert). Password must be
    /// at least 10 characters; role must be a known admin role.
    pub fn upsert(
        &mut self,
        username: &str,
        password: &str,
        role: &str,
        now_ms: u128,
    ) -> Result<Value, ApiError> {
        let username = username.trim().to_ascii_lowercase();
        if username.is_empty()
            || username.len() > 64
            || !username
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'))
        {
            return Err(ApiError::invalid("username must be 1-64 letters/digits/._-@"));
        }
        if password.chars().count() < 10 {
            return Err(ApiError::invalid("password must be at least 10 characters"));
        }
        if !ROLES.contains(&role) {
            return Err(ApiError::invalid(format!("unknown role {role:?}")));
        }
        let salt = Self::salt_for(&username, now_ms);
        let hash = password_hash(&salt, password);
        if let Some(existing) = self.users.iter_mut().find(|u| u.username == username) {
            existing.role = role.to_string();
            existing.disabled = false;
            existing.salt = salt;
            existing.password_hash = hash;
            existing.updated_ms = now_ms;
        } else {
            if self.users.len() >= 256 {
                return Err(ApiError::invalid("admin user store is full"));
            }
            self.users.push(AdminUser {
                username: username.clone(),
                role: role.to_string(),
                disabled: false,
                created_ms: now_ms,
                updated_ms: now_ms,
                salt,
                password_hash: hash,
            });
        }
        Ok(json!({ "username": username, "role": role, "disabled": false }))
    }

    /// Seed the first SUPER_ADMIN only when the store is empty
    /// (first-run bootstrap; never overwrites existing users).
    pub fn seed_super_admin(
        &mut self,
        username: &str,
        password: &str,
        now_ms: u128,
    ) -> Result<bool, ApiError> {
        if !self.users.is_empty() {
            return Ok(false);
        }
        self.upsert(username, password, "SUPER_ADMIN", now_ms)?;
        Ok(true)
    }

    pub fn set_disabled(
        &mut self,
        username: &str,
        disabled: bool,
        now_ms: u128,
    ) -> Result<Value, ApiError> {
        let username = username.trim().to_ascii_lowercase();
        let is_super = self
            .users
            .iter()
            .find(|u| u.username == username)
            .map(|u| u.role == "SUPER_ADMIN")
            .ok_or_else(|| ApiError::not_found(format!("user {username} not found")))?;
        // Never disable the last enabled super admin (lockout guard).
        if disabled && is_super {
            let others = self
                .users
                .iter()
                .filter(|u| u.username != username && u.role == "SUPER_ADMIN" && !u.disabled)
                .count();
            if others == 0 {
                return Err(ApiError::conflict(
                    "cannot disable the last enabled super admin",
                ));
            }
        }
        let user = self
            .users
            .iter_mut()
            .find(|u| u.username == username)
            .unwrap();
        user.disabled = disabled;
        user.updated_ms = now_ms;
        Ok(json!({ "username": username, "role": user.role, "disabled": disabled }))
    }

    /// Verify credentials. Unknown user, disabled user and wrong
    /// password all return the same 401 (no oracle); the hash is
    /// computed either way so timing does not reveal existence.
    pub fn authenticate(&self, username: &str, password: &str) -> Result<SessionClaims, ApiError> {
        let username = username.trim().to_ascii_lowercase();
        let user = self.users.iter().find(|u| u.username == username);
        let (salt, expected) = match user {
            Some(u) => (u.salt.as_str(), u.password_hash.as_str()),
            None => ("00000000000000000000000000000000", ""),
        };
        let candidate = password_hash(salt, password);
        let ok = user.is_some_and(|u| !u.disabled) && constant_time_eq(&candidate, expected);
        if !ok {
            return Err(ApiError {
                status: 401,
                code: "UNAUTHORIZED",
                message: "Authentication required".into(),
            });
        }
        let user = user.unwrap();
        Ok(SessionClaims {
            username: user.username.clone(),
            role: user.role.clone(),
            expires_unix: 0, // session expiry is set by issue_session
        })
    }

    /// Public list: no salt, no hash, ever.
    pub fn list(&self) -> Value {
        json!({ "items": self.users.iter().map(|u| json!({
            "username": u.username, "role": u.role, "disabled": u.disabled,
        })).collect::<Vec<_>>() })
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| format!("user store encode: {e}"))
    }

    pub fn from_json(text: &str) -> Result<AdminUserStore, String> {
        serde_json::from_str(text).map_err(|e| format!("user store decode: {e}"))
    }
}

// ---------------------------------------------------------------------------
// Console state + views + mutation dispatcher
// ---------------------------------------------------------------------------

/// Everything the editorial console operates on. The transport layer
/// owns persistence/HTTP; this state owns the decisions.
#[derive(Default)]
pub struct ConsoleState {
    pub db: NewsDb,
    pub pack: FeedPack,
    pub states: Vec<FeedState>,
    pub audit: AuditLog,
    pub imports: ImportHistory,
    pub push_ledger: PushLedger,
    pub push_registry: PushRegistry,
    pub users: AdminUserStore,
    /// True only when real FCM credentials are configured; otherwise
    /// push send records an honest DRY_RUN.
    pub fcm_configured: bool,
}

pub const CONSOLE_VIEWS: &[&str] = &[
    "dashboard", "feeds", "articles", "imports", "push", "waves", "audit", "reference",
    "users", "health", "metrics",
];

fn forbidden(action: &str) -> ApiError {
    ApiError {
        status: 403,
        code: "FORBIDDEN",
        message: format!("role may not perform {action}"),
    }
}

impl ConsoleState {
    pub fn new(db: NewsDb, pack: FeedPack) -> Self {
        ConsoleState { db, pack, ..Default::default() }
    }

    /// One console view as JSON. Every view requires `view`
    /// permission; `users` additionally requires `users`.
    pub fn view(
        &self,
        claims: &SessionClaims,
        view: &str,
        params: &Value,
        now_ms: u128,
    ) -> Result<Value, ApiError> {
        if !can(&claims.role, "view") {
            return Err(forbidden("view"));
        }
        let limit = params["limit"].as_u64().unwrap_or(50) as usize;
        let offset = params["offset"].as_u64().unwrap_or(0) as usize;
        match view {
            "dashboard" => Ok(dashboard(
                &self.db,
                &self.pack,
                &self.states,
                &self.imports,
                &self.push_ledger,
                now_ms,
            )),
            "feeds" => Ok(list_feeds(
                &self.pack,
                &self.states,
                params["q"].as_str(),
                params["health"].as_str(),
                params["sourceType"].as_str(),
                params["language"].as_str(),
                params["categoryKey"].as_str(),
                limit,
                offset,
            )),
            "articles" => {
                let state = params["state"].as_str().unwrap_or("pending");
                review_queue(&self.db, state, limit)
            }
            "imports" => Ok(self.imports.list(limit)),
            "push" => Ok(self.push_ledger.list(limit)),
            "waves" => Ok(activation_waves(&self.pack)),
            "audit" => Ok(self.audit.list(params["entity"].as_str(), limit, offset)),
            "reference" => Ok(reference(&self.db)),
            "users" => {
                if !can(&claims.role, "users") {
                    return Err(forbidden("users"));
                }
                Ok(self.users.list())
            }
            "health" => Ok(json!({
                "liveness": crate::admin::liveness(now_ms, now_ms),
                "readiness": crate::admin::readiness(true, self.db.len(), self.pack.feeds.len()),
            })),
            "metrics" => Ok(json!({
                "prometheus": prometheus_metrics(
                    &self.db, &self.pack, &self.states, &self.push_ledger, now_ms)
            })),
            other => Err(ApiError::invalid(format!("unknown console view {other:?}"))),
        }
    }

    fn audit(&mut self, claims: &SessionClaims, action: &str, entity: &str, id: &str, now_ms: u128) {
        self.audit.record(AuditEntry {
            actor: claims.username.clone(),
            action: action.to_string(),
            entity: entity.to_string(),
            entity_id: id.to_string(),
            before: None,
            after: None,
            at_ms: now_ms,
        });
    }

    /// Apply one console mutation. Role-checked against the admin
    /// permission matrix, audited on success, denial and failure.
    /// Unknown actions are refused (fail closed). Payloads never
    /// carry secrets into the audit log (ids/actions only).
    pub fn mutate(
        &mut self,
        claims: &SessionClaims,
        action: &str,
        payload: &Value,
        now_ms: u128,
    ) -> Result<Value, ApiError> {
        // (required permission, entity) per action.
        let (permission, entity): (&str, &str) = match action {
            "feed.create" | "feed.update" => ("feed_edit", "feed"),
            "feed.remove" => ("feed_disable", "feed"),
            "feed.test" => ("feed_test", "feed"),
            "article.create" | "article.update" | "article.delete" | "article.review"
            | "article.review_bulk" | "cluster.merge" | "cluster.split" => ("breaking", "article"),
            "article.duplicate_check" => ("view", "article"),
            "opml.import_dryrun" => ("import_dryrun", "feedpack"),
            "opml.import_commit" => ("import_commit", "feedpack"),
            "push.preview" => ("view", "push"),
            "push.send" => ("push_send", "push"),
            "user.upsert" | "user.disable" | "user.enable" => ("users", "user"),
            "activation.plan" => ("view", "feedpack"),
            other => {
                self.audit(claims, &format!("{other}:unknown"), "console", "", now_ms);
                return Err(ApiError::invalid(format!("unknown console action {other:?}")));
            }
        };
        if !can(&claims.role, permission) {
            self.audit(claims, &format!("{action}:denied"), entity, "", now_ms);
            return Err(forbidden(action));
        }
        let result = self.mutate_inner(action, payload, claims, now_ms);
        let entity_id = payload["id"]
            .as_str()
            .or_else(|| payload["username"].as_str())
            .unwrap_or("")
            .to_string();
        match &result {
            Ok(_) => self.audit(claims, action, entity, &entity_id, now_ms),
            Err(_) => self.audit(claims, &format!("{action}:failed"), entity, &entity_id, now_ms),
        }
        result
    }

    fn mutate_inner(
        &mut self,
        action: &str,
        payload: &Value,
        claims: &SessionClaims,
        now_ms: u128,
    ) -> Result<Value, ApiError> {
        let req_str = |key: &str| -> Result<String, ApiError> {
            payload[key]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| ApiError::invalid(format!("{key} is required")))
        };
        match action {
            "feed.create" => {
                let feed: FeedSource = serde_json::from_value(payload.clone())
                    .map_err(|e| ApiError::invalid(format!("feed payload: {e}")))?;
                crate::admin::create_feed(&mut self.pack, feed)
            }
            "feed.update" => {
                let patch: FeedPatch = serde_json::from_value(payload["patch"].clone())
                    .map_err(|e| ApiError::invalid(format!("patch payload: {e}")))?;
                update_feed(&mut self.pack, &self.states, &req_str("id")?, &patch)
            }
            "feed.remove" => {
                let id = req_str("id")?;
                if remove_feed(&mut self.pack, &id) {
                    Ok(json!({ "removed": true, "id": id }))
                } else {
                    Err(ApiError::not_found(format!("feed {id} not found")))
                }
            }
            "feed.test" => {
                // Diagnostics only, no writes: registry detail + the
                // retry explanation the health surface computes.
                crate::admin::feed_detail(&self.pack, &self.states, &req_str("id")?)
            }
            "article.create" => {
                let req: ArticleCreateRequest = serde_json::from_value(payload.clone())
                    .map_err(|e| ApiError::invalid(format!("article payload: {e}")))?;
                create_article(&mut self.db, &req, now_ms)
            }
            "article.update" => {
                let req: ArticlePatchRequest = serde_json::from_value(payload["patch"].clone())
                    .map_err(|e| ApiError::invalid(format!("patch payload: {e}")))?;
                update_article(&mut self.db, &req_str("id")?, &req, now_ms)
            }
            "article.delete" => delete_article(&mut self.db, &req_str("id")?),
            "article.review" => review_article(
                &mut self.db,
                &req_str("id")?,
                &req_str("state")?,
                payload["note"].as_str().map(str::to_string),
                now_ms,
            ),
            "article.review_bulk" => {
                let ids: Vec<String> = serde_json::from_value(payload["ids"].clone())
                    .map_err(|e| ApiError::invalid(format!("ids payload: {e}")))?;
                review_articles_bulk(
                    &mut self.db,
                    &ids,
                    &req_str("state")?,
                    payload["note"].as_str().map(str::to_string),
                    now_ms,
                )
            }
            "article.duplicate_check" => editorial_duplicate_check(
                &self.db,
                &req_str("title")?,
                payload["originalUrl"].as_str(),
            ),
            "cluster.merge" => {
                merge_clusters(&mut self.db, &req_str("from")?, &req_str("into")?)
            }
            "cluster.split" => split_article_cluster(&mut self.db, &req_str("id")?),
            "opml.import_dryrun" | "opml.import_commit" => {
                let xml = req_str("opml")?;
                let dry_run = action == "opml.import_dryrun";
                let version = payload["version"].as_str().unwrap_or("console-import");
                if dry_run {
                    // Import into a scratch pack: report only.
                    let mut scratch = self.pack.clone();
                    let report = crate::api::opml_import(
                        &mut scratch,
                        &xml,
                        payload["replace"].as_bool().unwrap_or(false),
                    )?;
                    self.imports.record(
                        version,
                        &claims.username,
                        true,
                        &scratch_import_report(&report),
                        now_ms,
                    );
                    Ok(json!({ "dryRun": true, "report": report }))
                } else {
                    let report = crate::api::opml_import(
                        &mut self.pack,
                        &xml,
                        payload["replace"].as_bool().unwrap_or(false),
                    )?;
                    self.imports.record(
                        version,
                        &claims.username,
                        false,
                        &scratch_import_report(&report),
                        now_ms,
                    );
                    Ok(json!({ "dryRun": false, "report": report }))
                }
            }
            "push.preview" => {
                let req: PushSendRequest = serde_json::from_value(payload.clone())
                    .map_err(|e| ApiError::invalid(format!("push payload: {e}")))?;
                Ok(self.push_ledger.preview(&self.push_registry, &req, now_ms))
            }
            "push.send" => {
                let req: PushSendRequest = serde_json::from_value(payload.clone())
                    .map_err(|e| ApiError::invalid(format!("push payload: {e}")))?;
                self.push_ledger.send(
                    &self.push_registry,
                    &req,
                    &claims.username,
                    self.fcm_configured,
                    now_ms,
                )
            }
            "user.upsert" => self.users.upsert(
                &req_str("username")?,
                &req_str("password")?,
                &req_str("role")?,
                now_ms,
            ),
            "user.disable" => self.users.set_disabled(&req_str("username")?, true, now_ms),
            "user.enable" => self.users.set_disabled(&req_str("username")?, false, now_ms),
            "activation.plan" => {
                let wave = payload["wave"].as_u64().unwrap_or(1) as u8;
                activation_plan(&self.pack, wave)
            }
            _ => unreachable!("action validated by mutate"),
        }
    }

    /// OPML export for the console download button.
    pub fn export_opml(&self) -> Value {
        opml_export(&self.pack)
    }
}

fn scratch_import_report(report: &Value) -> crate::opml::OpmlImportReport {
    let n = |key: &str| report[key].as_u64().unwrap_or(0) as usize;
    crate::opml::OpmlImportReport {
        pack_title: report["packTitle"].as_str().unwrap_or("").to_string(),
        seen: n("seen"),
        added: n("added"),
        duplicates: n("duplicates"),
        invalid: n("invalid"),
        invalid_urls: Vec::new(),
        blocked: n("blocked"),
        blocked_urls: Vec::new(),
        truncated: n("truncated"),
        total: n("total"),
    }
}

// ---------------------------------------------------------------------------
// Console HTML (traceability 4.1)
// ---------------------------------------------------------------------------

/// Render one editorial console view as a self-contained English
/// HTML page. Forms carry `data-action` names matching
/// [`ConsoleState::mutate`]; the transport layer posts them back as
/// mutation JSON. No inline scripts, no secrets in the page.
pub fn render_console_html(
    state: &ConsoleState,
    claims: &SessionClaims,
    view: &str,
    now_ms: u128,
) -> Result<String, ApiError> {
    let data = state.view(claims, view, &json!({ "limit": 50 }), now_ms)?;
    let mut body = String::new();
    body.push_str("<h1>News editorial console</h1><nav>");
    for name in CONSOLE_VIEWS {
        body.push_str(&format!(
            "<a href=\"/admin/?view={name}\">{}</a>",
            escape_html(&title_case(name))
        ));
    }
    body.push_str(&format!(
        "</nav><p class=\"muted\">Signed in as {} ({})</p>",
        escape_html(&claims.username),
        escape_html(&claims.role)
    ));
    body.push_str(&format!("<h2>{}</h2>", escape_html(&title_case(view))));
    match view {
        "dashboard" => {
            body.push_str(&format!(
                "<section class=\"card\"><p>Feeds: {} (enabled wave 1: {}) · Articles: {} \
                 (last 24h: {}) · Breaking active: {} · Push last 24h: {}</p></section>",
                vtext(&data["feedsTotal"]),
                vtext(&data["feedsEnabled"]),
                vtext(&data["articlesTotal"]),
                vtext(&data["articlesLast24h"]),
                vtext(&data["breakingActive"]),
                vtext(&data["pushSentLast24h"]),
            ));
            if let Some(failing) = data["topFailingDomains"].as_array() {
                if !failing.is_empty() {
                    body.push_str("<section class=\"card\"><h3>Top failing domains</h3><ul>");
                    for row in failing {
                        body.push_str(&format!(
                            "<li>{}: {} failures</li>",
                            vtext(&row["domain"]),
                            vtext(&row["failures"])
                        ));
                    }
                    body.push_str("</ul></section>");
                }
            }
        }
        "feeds" => {
            body.push_str(
                "<form data-action=\"feed.create\"><label>Title <input name=\"title\"></label>\
                 <label>Feed URL <input name=\"xml_url\"></label>\
                 <button type=\"submit\">Add feed</button></form>",
            );
            body.push_str(&table_from_items(
                &data,
                &["title", "xmlUrl", "language", "sourceType", "health", "wave"],
            ));
        }
        "articles" => {
            body.push_str(&format!(
                "<p>Review queue: {} pending. Approve/reject posts \
                 <code>article.review</code>.</p>",
                vtext(&data["total"])
            ));
            body.push_str(&article_rows(&data));
        }
        "imports" => {
            body.push_str(
                "<form data-action=\"opml.import_dryrun\"><label>OPML \
                 <textarea name=\"opml\"></textarea></label>\
                 <button type=\"submit\">Dry-run import</button></form>",
            );
            body.push_str(&table_from_items(
                &data,
                &["version", "actor", "dryRun", "seen", "added", "total", "at"],
            ));
        }
        "push" => {
            body.push_str(
                "<form data-action=\"push.preview\"><label>Topic <input name=\"topic\"></label>\
                 <label>Title <input name=\"title\"></label>\
                 <button type=\"submit\">Preview push</button></form>\
                 <p class=\"muted\">Send requires confirm and records DRY_RUN \
                 unless FCM credentials are configured.</p>",
            );
            body.push_str(&table_from_items(
                &data,
                &["topic", "title", "status", "audience", "actor", "at"],
            ));
        }
        "waves" => {
            body.push_str(&table_from_items(
                &data,
                &["wave", "name", "feeds", "enabledFeeds"],
            ));
        }
        "audit" => {
            body.push_str(&table_from_items(
                &data,
                &["actor", "action", "entity", "entityId", "at"],
            ));
        }
        "reference" => {
            body.push_str("<section class=\"card\"><h3>Categories</h3><ul>");
            if let Some(items) = data["categories"].as_array() {
                for item in items {
                    body.push_str(&format!("<li>{}</li>", vtext(&item["name"])));
                }
            }
            body.push_str("</ul><h3>Provinces</h3><ul>");
            if let Some(items) = data["provinces"].as_array() {
                for item in items {
                    body.push_str(&format!(
                        "<li>{} ({})</li>",
                        vtext(&item["name"]),
                        vtext(&item["recentStoryCount"])
                    ));
                }
            }
            body.push_str("</ul></section>");
        }
        "users" => {
            body.push_str(
                "<form data-action=\"user.upsert\"><label>Username <input name=\"username\"></label>\
                 <label>Password <input name=\"password\" type=\"password\"></label>\
                 <label>Role <input name=\"role\"></label>\
                 <button type=\"submit\">Save user</button></form>",
            );
            body.push_str(&table_from_items(&data, &["username", "role", "disabled"]));
        }
        "health" => {
            body.push_str(&format!(
                "<section class=\"card\"><p>Status: {} · Articles: {} · Feeds: {}</p></section>",
                vtext(&data["readiness"]["status"]),
                vtext(&data["readiness"]["articles"]),
                vtext(&data["readiness"]["feeds"]),
            ));
        }
        "metrics" => {
            body.push_str(&format!(
                "<pre>{}</pre>",
                escape_html(data["prometheus"].as_str().unwrap_or(""))
            ));
        }
        _ => {}
    }
    Ok(page("News editorial console", &body))
}

fn title_case(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn table_from_items(data: &Value, columns: &[&str]) -> String {
    let Some(items) = data["items"].as_array() else {
        return "<p class=\"muted\">No rows.</p>".into();
    };
    if items.is_empty() {
        return "<p class=\"muted\">No rows.</p>".into();
    }
    let mut out = String::from("<table><tr>");
    for column in columns {
        out.push_str(&format!("<th>{}</th>", escape_html(column)));
    }
    out.push_str("</tr>");
    for item in items {
        out.push_str("<tr>");
        for column in columns {
            out.push_str(&format!("<td>{}</td>", vtext(&item[column])));
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
    out
}

fn article_rows(data: &Value) -> String {
    let Some(items) = data["items"].as_array() else {
        return "<p class=\"muted\">No articles.</p>".into();
    };
    if items.is_empty() {
        return "<p class=\"muted\">No articles.</p>".into();
    }
    let mut out = String::new();
    for item in items {
        out.push_str(&format!(
            "<article class=\"card\" dir=\"auto\" lang=\"{}\"><h3>{}</h3>\
             <p class=\"muted\">{} · {} · state {}</p><p>{}</p></article>",
            escape_html(item["language"].as_str().unwrap_or("en")),
            vtext(&item["title"]),
            vtext(&item["source"]["name"]),
            vtext(&item["language"]),
            vtext(&item["reviewState"]),
            vtext(&item["summary"]),
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// Android-equivalent web reader (traceability 4.2 + section 5)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReaderSettings {
    /// Content language filter: fa | ps | en (UI stays English).
    pub language: String,
    /// light | dark | system
    pub theme: String,
    /// 0.8..=1.6
    pub text_scale: f64,
    pub data_saver: bool,
    pub cache_budget_bytes: u64,
    /// Optional server base URL (https, or http loopback for dev).
    pub server_url: Option<String>,
    pub topics: Vec<String>,
    pub followed_province: Option<String>,
}

impl Default for ReaderSettings {
    fn default() -> Self {
        ReaderSettings {
            language: "fa".into(),
            theme: "system".into(),
            text_scale: 1.0,
            data_saver: false,
            cache_budget_bytes: 50 * 1024 * 1024,
            server_url: None,
            topics: Vec::new(),
            followed_province: None,
        }
    }
}

impl ReaderSettings {
    pub fn validate(&self) -> Result<(), ApiError> {
        if !["fa", "ps", "en"].contains(&self.language.as_str()) {
            return Err(ApiError::invalid("language must be fa, ps or en"));
        }
        if !["light", "dark", "system"].contains(&self.theme.as_str()) {
            return Err(ApiError::invalid("theme must be light, dark or system"));
        }
        if !(0.8..=1.6).contains(&self.text_scale) {
            return Err(ApiError::invalid("text scale must be 0.8 to 1.6"));
        }
        if self.cache_budget_bytes > 1024 * 1024 * 1024 {
            return Err(ApiError::invalid("cache budget exceeds 1 GiB"));
        }
        if let Some(url) = &self.server_url {
            validate_server_url(url)?;
        }
        Ok(())
    }
}

/// Server URL test/save rule: https anywhere, http only loopback.
pub fn validate_server_url(url: &str) -> Result<String, ApiError> {
    let url = url.trim().trim_end_matches('/');
    if let Some(rest) = url.strip_prefix("http://") {
        let host = rest.split(['/', ':', '?']).next().unwrap_or("");
        if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
            return Err(ApiError::invalid(
                "server URL must be https (http only for loopback)",
            ));
        }
        return Ok(url.to_string());
    }
    safe_url(url)
        .filter(|u| u.starts_with("https://"))
        .ok_or_else(|| ApiError::invalid("server URL must be a plain https URL"))
}

/// Reader state: the Room-equivalent local store, as JSON the client
/// persists (localStorage/IndexedDB in the PWA, a file in tests).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReaderState {
    pub settings: ReaderSettings,
    /// Saved article ids, newest first.
    pub saved_ids: Vec<String>,
    pub read_ids: Vec<String>,
    pub recent_searches: Vec<String>,
    /// Article ids kept for offline reading.
    pub offline_ids: Vec<String>,
    pub last_sync_ms: u128,
    pub notifications_seen_ms: u128,
    pub onboarded: bool,
}

impl ReaderState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn toggle_saved(&mut self, article_id: &str) -> bool {
        if let Some(pos) = self.saved_ids.iter().position(|id| id == article_id) {
            self.saved_ids.remove(pos);
            self.offline_ids.retain(|id| id != article_id);
            false
        } else {
            self.saved_ids.insert(0, article_id.to_string());
            self.saved_ids.truncate(1000);
            if !self.offline_ids.contains(&article_id.to_string()) {
                self.offline_ids.push(article_id.to_string());
            }
            true
        }
    }

    pub fn mark_read(&mut self, article_id: &str) {
        if !self.read_ids.contains(&article_id.to_string()) {
            self.read_ids.push(article_id.to_string());
            if self.read_ids.len() > 5000 {
                self.read_ids.drain(..1000);
            }
        }
    }

    pub fn record_search(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            return;
        }
        self.recent_searches.retain(|q| q != query);
        self.recent_searches.insert(0, query.chars().take(200).collect());
        self.recent_searches.truncate(20);
    }

    /// Offline cache budget enforcement (Room eviction equivalent):
    /// drop oldest offline copies (never saved bookmarks) until the
    /// estimated size fits. Returns evicted ids.
    pub fn prune_cache(&mut self, db: &NewsDb) -> Vec<String> {
        let size_of = |id: &str| -> u64 {
            db.get(id)
                .map(|a| {
                    (a.title.len()
                        + a.summary.len()
                        + a.full_text.as_deref().map(str::len).unwrap_or(0)
                        + 512) as u64
                })
                .unwrap_or(0)
        };
        let mut total: u64 = self.offline_ids.iter().map(|id| size_of(id)).sum();
        let mut evicted = Vec::new();
        while total > self.settings.cache_budget_bytes && !self.offline_ids.is_empty() {
            // Oldest = last saved that is not in the newest half.
            let pos = self.offline_ids.len() - 1;
            let id = self.offline_ids.remove(pos);
            total = total.saturating_sub(size_of(&id));
            evicted.push(id);
        }
        evicted
    }

    /// Background sync plan (WorkManager equivalent): refresh every
    /// 30m, push-token sync every 24h, cache cleanup every 12h.
    pub fn sync_plan(&self, now_ms: u128) -> Value {
        let due = |interval_ms: u128| {
            self.last_sync_ms == 0 || now_ms.saturating_sub(self.last_sync_ms) >= interval_ms
        };
        json!({
            "refreshDue": due(30 * 60_000),
            "pushSyncDue": due(24 * 3_600_000),
            "cacheCleanupDue": due(12 * 3_600_000),
            "intervalsMinutes": { "refresh": 30, "pushSync": 1440, "cacheCleanup": 720 },
            "lastSyncMs": self.last_sync_ms,
        })
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| format!("reader state encode: {e}"))
    }

    pub fn from_json(text: &str) -> Result<ReaderState, String> {
        let state: ReaderState =
            serde_json::from_str(text).map_err(|e| format!("reader state decode: {e}"))?;
        state.settings.validate().map_err(|e| e.message)?;
        Ok(state)
    }
}

/// Onboarding payload: bundled/imported source groups, language
/// choice, optional server URL (Android onboarding equivalent).
pub fn reader_onboarding(pack: &FeedPack, settings: &ReaderSettings) -> Value {
    let mut languages: Vec<String> = Vec::new();
    for feed in &pack.feeds {
        if let Some(language) = &feed.language {
            if !languages.contains(language) {
                languages.push(language.clone());
            }
        }
    }
    languages.sort();
    json!({
        "sources": pack.feeds.len(),
        "groups": pack.folders(),
        "languages": languages,
        "selectedLanguage": settings.language,
        "serverUrl": settings.server_url,
        "serverUrlRule": "https anywhere; http only for loopback development",
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReaderRoute {
    Home,
    Afghanistan,
    World,
    Categories,
    More,
    Article(String),
    Province(String),
    Category(String),
    Search(String),
    Saved,
    Provinces,
    Sources,
    Notifications,
    Settings,
    About,
    Onboarding,
}

/// Parse a reader deep link: `app://article/{id}` (push), web paths
/// `/reader/...`, or bare section names. Traversal/control input is
/// refused.
pub fn parse_reader_route(raw: &str) -> Result<ReaderRoute, ApiError> {
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(|c| c.is_control()) || raw.contains("..") {
        return Err(ApiError::invalid("invalid reader link"));
    }
    let (path, query) = match raw.split_once('?') {
        Some((p, q)) => (p, q),
        None => (raw, ""),
    };
    let path = path
        .strip_prefix("app://")
        .or_else(|| path.strip_prefix("/reader/"))
        .or_else(|| path.strip_prefix("reader/"))
        .unwrap_or(path)
        .trim_matches('/');
    let mut parts = path.splitn(2, '/');
    let head = parts.next().unwrap_or("");
    let tail = parts.next().unwrap_or("");
    let id = |tail: &str| -> Result<String, ApiError> {
        if tail.is_empty()
            || tail.len() > 128
            || !tail.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err(ApiError::invalid("invalid id in reader link"));
        }
        Ok(tail.to_string())
    };
    match head {
        "" | "home" => Ok(ReaderRoute::Home),
        "afghanistan" => Ok(ReaderRoute::Afghanistan),
        "world" => Ok(ReaderRoute::World),
        "categories" if tail.is_empty() => Ok(ReaderRoute::Categories),
        "category" => Ok(ReaderRoute::Category(id(tail)?)),
        "more" => Ok(ReaderRoute::More),
        "article" => Ok(ReaderRoute::Article(id(tail)?)),
        "province" => Ok(ReaderRoute::Province(id(tail)?)),
        "provinces" => Ok(ReaderRoute::Provinces),
        "sources" => Ok(ReaderRoute::Sources),
        "saved" => Ok(ReaderRoute::Saved),
        "notifications" => Ok(ReaderRoute::Notifications),
        "settings" => Ok(ReaderRoute::Settings),
        "about" => Ok(ReaderRoute::About),
        "onboarding" => Ok(ReaderRoute::Onboarding),
        "search" => {
            let q = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("q="))
                .unwrap_or(tail)
                .replace('+', " ");
            Ok(ReaderRoute::Search(percent_decode(&q)))
        }
        other => Err(ApiError::invalid(format!("unknown reader section {other:?}"))),
    }
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(value) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Installable PWA manifest (Android-equivalent install surface).
pub fn reader_manifest() -> Value {
    json!({
        "name": "Afghanistan News Reader",
        "short_name": "News Reader",
        "start_url": "/reader/",
        "scope": "/reader/",
        "display": "standalone",
        "background_color": "#111111",
        "theme_color": "#111111",
        "icons": [],
    })
}

/// Service worker caching the reader shell + saved article pages for
/// offline reading. Only same-origin `/reader/` URLs are cached.
pub fn reader_service_worker(saved_article_ids: &[String]) -> String {
    let urls: Vec<String> = saved_article_ids
        .iter()
        .filter(|id| {
            !id.is_empty()
                && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        })
        .take(200)
        .map(|id| format!("\"/reader/article/{id}\""))
        .collect();
    format!(
        "const CACHE='news-reader-v1';\n\
         const CORE=['/reader/','/reader/saved','/reader/settings'{}];\n\
         self.addEventListener('install',e=>{{e.waitUntil(caches.open(CACHE).then(c=>c.addAll(CORE)))}});\n\
         self.addEventListener('fetch',e=>{{const u=new URL(e.request.url);\
         if(u.origin!==location.origin||!u.pathname.startsWith('/reader/'))return;\
         e.respondWith(caches.match(e.request).then(hit=>hit||fetch(e.request).then(r=>{{\
         const copy=r.clone();caches.open(CACHE).then(c=>c.put(e.request,copy));return r;}})\
         .catch(()=>caches.match('/reader/'))))}});\n",
        if urls.is_empty() {
            String::new()
        } else {
            format!(",{}", urls.join(","))
        }
    )
}

fn reader_nav() -> &'static str {
    "<nav><a href=\"/reader/\">Home</a><a href=\"/reader/afghanistan\">Afghanistan</a>\
     <a href=\"/reader/world\">World</a><a href=\"/reader/categories\">Categories</a>\
     <a href=\"/reader/saved\">Saved</a><a href=\"/reader/search\">Search</a>\
     <a href=\"/reader/provinces\">Provinces</a><a href=\"/reader/sources\">Sources</a>\
     <a href=\"/reader/notifications\">Notifications</a>\
     <a href=\"/reader/settings\">Settings</a><a href=\"/reader/more\">More</a></nav>"
}

fn article_card(item: &Value, state: &ReaderState) -> String {
    let id = item["id"].as_str().unwrap_or("");
    let saved = state.saved_ids.iter().any(|saved| saved == id);
    let image = if state.settings.data_saver {
        String::new()
    } else {
        item["imageUrl"]
            .as_str()
            .and_then(safe_url)
            .map(|url| format!("<img src=\"{}\" alt=\"\" loading=\"lazy\">", escape_html(&url)))
            .unwrap_or_default()
    };
    format!(
        "<article class=\"card\" dir=\"auto\" lang=\"{}\">{image}\
         <h3><a href=\"/reader/article/{}\">{}</a></h3>\
         <p class=\"muted\">{} · {}{}</p><p>{}</p>\
         <form data-action=\"reader.toggle_saved\"><input type=\"hidden\" name=\"id\" value=\"{}\">\
         <button type=\"submit\">{}</button></form></article>",
        escape_html(item["language"].as_str().unwrap_or("en")),
        escape_html(id),
        vtext(&item["title"]),
        vtext(&item["source"]["name"]),
        vtext(&item["language"]),
        if item["isBreaking"].as_bool().unwrap_or(false) {
            " · <span class=\"badge\">Breaking</span>"
        } else {
            ""
        },
        vtext(&item["summary"]),
        escape_html(id),
        if saved { "Saved" } else { "Save" },
    )
}

fn article_cards(items: &Value, state: &ReaderState) -> String {
    match items.as_array() {
        Some(items) if !items.is_empty() => {
            items.iter().map(|item| article_card(item, state)).collect()
        }
        _ => "<p class=\"muted\">No stories yet.</p>".into(),
    }
}

/// Render one reader route as a self-contained English-UI page.
/// Article text (fa/ps/en data) is escaped, `dir="auto"`, with the
/// reader's text scale and data-saver settings applied.
pub fn render_reader_html(
    db: &NewsDb,
    pack: &FeedPack,
    state: &ReaderState,
    route: &ReaderRoute,
    now_ms: u128,
) -> Result<String, ApiError> {
    state.settings.validate()?;
    let mut body = String::new();
    body.push_str("<h1>Afghanistan News</h1>");
    body.push_str(reader_nav());
    let scale = state.settings.text_scale;
    body.push_str(&format!("<main style=\"font-size:{}rem\">", scale));
    match route {
        ReaderRoute::Home | ReaderRoute::Afghanistan | ReaderRoute::World => {
            let home = home_with_topics(
                db,
                state.settings.followed_province.as_deref(),
                Some(&state.settings.language),
                &state.settings.topics,
            );
            let (title, key) = match route {
                ReaderRoute::Afghanistan => ("Afghanistan", "latestAfghanistan"),
                ReaderRoute::World => ("World", "world"),
                _ => ("Top stories", "topStories"),
            };
            if matches!(route, ReaderRoute::Home) {
                if home["breaking"].as_array().is_some_and(|a| !a.is_empty()) {
                    body.push_str("<h2>Breaking</h2>");
                    body.push_str(&article_cards(&home["breaking"], state));
                }
            }
            body.push_str(&format!("<h2>{title}</h2>"));
            body.push_str(&article_cards(&home[key], state));
            if matches!(route, ReaderRoute::Home) {
                for (label, key) in [("Economy", "economy"), ("Jobs", "jobs")] {
                    if home[key].as_array().is_some_and(|a| !a.is_empty()) {
                        body.push_str(&format!("<h2>{label}</h2>"));
                        body.push_str(&article_cards(&home[key], state));
                    }
                }
                if let Some(sections) = home["personalizedSections"].as_array() {
                    for section in sections {
                        body.push_str(&format!("<h2>{}</h2>", vtext(&section["title"])));
                        body.push_str(&article_cards(&section["articles"], state));
                    }
                }
            }
        }
        ReaderRoute::Categories => {
            body.push_str("<h2>Categories</h2><ul>");
            if let Some(items) = categories()["items"].as_array() {
                for item in items {
                    body.push_str(&format!(
                        "<li><a href=\"/reader/category/{}\">{}</a></li>",
                        escape_html(item["id"].as_str().unwrap_or("")),
                        vtext(&item["name"])
                    ));
                }
            }
            body.push_str("</ul>");
        }
        ReaderRoute::Category(category) => {
            let results = search_articles_ranked(
                db,
                &format!("category:{category}"),
                Some(category),
                Some(&state.settings.language),
                30,
            )?;
            body.push_str(&format!("<h2>{}</h2>", escape_html(&title_case(category))));
            body.push_str(&article_cards(&results["items"], state));
        }
        ReaderRoute::Article(id) => {
            let article = db
                .get(id)
                .filter(|a| a.is_public_at(now_ms))
                .ok_or_else(|| ApiError::not_found(format!("article {id} not found")))?;
            let item = article_json(db, article);
            let original = safe_url(&article.original_url)
                .map(|url| {
                    format!(
                        "<p><a href=\"{}\" rel=\"noopener noreferrer\">Read original</a> · \
                         <a href=\"/reader/article/{}\">Share link</a></p>",
                        escape_html(&url),
                        escape_html(id)
                    )
                })
                .unwrap_or_default();
            let image = if state.settings.data_saver {
                String::new()
            } else {
                article
                    .image_url
                    .as_deref()
                    .and_then(safe_url)
                    .map(|url| {
                        format!("<img src=\"{}\" alt=\"\" loading=\"lazy\">", escape_html(&url))
                    })
                    .unwrap_or_default()
            };
            let text = article
                .full_text
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(&article.summary);
            let paragraphs: String = text
                .split("\n\n")
                .map(|p| format!("<p>{}</p>", escape_html(p.trim())))
                .collect();
            body.push_str(&format!(
                "<article dir=\"auto\" lang=\"{}\">{image}<h2>{}</h2>\
                 <p class=\"muted\">{} · {}</p>{paragraphs}{original}</article>",
                escape_html(&article.language),
                vtext(&item["title"]),
                vtext(&item["source"]["name"]),
                vtext(&item["publishedAt"]),
            ));
            let related = crate::api::related_articles(db, id, 5)?;
            if related["items"].as_array().is_some_and(|a| !a.is_empty()) {
                body.push_str("<h2>Related coverage</h2>");
                body.push_str(&article_cards(&related["items"], state));
            }
        }
        ReaderRoute::Province(province) => {
            let results = crate::api::province_articles(db, province, None, 30)?;
            body.push_str(&format!("<h2>{}</h2>", escape_html(&title_case(province))));
            body.push_str(&article_cards(&results["items"], state));
        }
        ReaderRoute::Provinces => {
            body.push_str("<h2>Provinces</h2><ul>");
            if let Some(items) = provinces(db)["items"].as_array() {
                for item in items {
                    body.push_str(&format!(
                        "<li><a href=\"/reader/province/{}\">{}</a> ({})</li>",
                        escape_html(item["id"].as_str().unwrap_or("")),
                        vtext(&item["name"]),
                        vtext(&item["recentStoryCount"])
                    ));
                }
            }
            body.push_str("</ul>");
        }
        ReaderRoute::Sources => {
            body.push_str("<h2>Sources</h2><ul>");
            if let Some(items) = sources_registry(db, pack)["items"].as_array() {
                for item in items {
                    body.push_str(&format!(
                        "<li>{} — {} · trust {} · {} articles</li>",
                        vtext(&item["name"]),
                        vtext(&item["transparencyLabel"]),
                        vtext(&item["trustWeight"]),
                        vtext(&item["articleCount"])
                    ));
                }
            }
            body.push_str("</ul>");
        }
        ReaderRoute::Saved => {
            body.push_str("<h2>Saved</h2>");
            let items: Vec<Value> = state
                .saved_ids
                .iter()
                .filter_map(|id| db.get(id))
                .map(|a| article_json(db, a))
                .collect();
            body.push_str(&article_cards(&json!(items), state));
            body.push_str(&format!(
                "<p class=\"muted\">{} saved · {} kept offline · cache budget {} MB</p>",
                state.saved_ids.len(),
                state.offline_ids.len(),
                state.settings.cache_budget_bytes / (1024 * 1024)
            ));
        }
        ReaderRoute::Search(query) => {
            body.push_str(
                "<h2>Search</h2><form data-action=\"reader.search\">\
                 <label>Search <input name=\"q\"></label>\
                 <button type=\"submit\">Search</button></form>",
            );
            if !state.recent_searches.is_empty() {
                body.push_str("<p>Recent: ");
                for recent in &state.recent_searches {
                    body.push_str(&format!(
                        "<a href=\"/reader/search?q={}\">{}</a> ",
                        escape_html(recent),
                        escape_html(recent)
                    ));
                }
                body.push_str("</p>");
            }
            if !query.trim().is_empty() {
                let results = search_articles_ranked(
                    db,
                    query,
                    None,
                    Some(&state.settings.language),
                    30,
                )?;
                body.push_str(&article_cards(&results["items"], state));
            }
        }
        ReaderRoute::Notifications => {
            body.push_str("<h2>Notifications</h2>");
            let inbox = notifications(db, state.notifications_seen_ms, 50);
            if let Some(items) = inbox["items"].as_array() {
                if items.is_empty() {
                    body.push_str("<p class=\"muted\">No breaking notifications.</p>");
                }
                for item in items {
                    body.push_str(&format!(
                        "<article class=\"card\" dir=\"auto\" lang=\"{}\">\
                         <h3><a href=\"/reader/article/{}\">{}</a></h3>\
                         <p class=\"muted\">{}</p></article>",
                        escape_html(item["language"].as_str().unwrap_or("en")),
                        escape_html(item["articleId"].as_str().unwrap_or("")),
                        vtext(&item["title"]),
                        vtext(&item["discoveredAt"])
                    ));
                }
            }
        }
        ReaderRoute::Settings => {
            let s = &state.settings;
            body.push_str(&format!(
                "<h2>Settings</h2><form data-action=\"reader.settings\">\
                 <label>Content language <input name=\"language\" value=\"{}\"></label>\
                 <label>Theme <input name=\"theme\" value=\"{}\"></label>\
                 <label>Text scale <input name=\"textScale\" value=\"{}\"></label>\
                 <label>Data saver <input name=\"dataSaver\" type=\"checkbox\"{}></label>\
                 <label>Cache budget (MB) <input name=\"cacheBudgetMb\" value=\"{}\"></label>\
                 <label>Server URL <input name=\"serverUrl\" value=\"{}\"></label>\
                 <button type=\"submit\">Save settings</button></form>\
                 <p class=\"muted\">Interface language is English; fa/ps/en selects story content.</p>\
                 <section class=\"card\"><h3>Breaking notifications</h3>\
                 <p class=\"muted\" id=\"push-status\">Checking push status...</p>\
                 <button type=\"button\" id=\"push-enable\">Enable notifications</button>\
                 <button type=\"button\" id=\"push-disable\">Disable</button></section>\
                 <script>document.addEventListener('DOMContentLoaded',function(){{\
                 var el=document.getElementById('push-status');\
                 function show(r){{el.textContent=r.detail||r.state;}}\
                 if(window.NewsPush){{NewsPush.status().then(show).catch(function(){{show({{state:'error'}});}});\
                 document.getElementById('push-enable').onclick=function(){{NewsPush.enable(['breaking']).then(show);}};\
                 document.getElementById('push-disable').onclick=function(){{NewsPush.disable().then(show);}};}}}});</script>",
                escape_html(&s.language),
                escape_html(&s.theme),
                s.text_scale,
                if s.data_saver { " checked" } else { "" },
                s.cache_budget_bytes / (1024 * 1024),
                escape_html(s.server_url.as_deref().unwrap_or(""))
            ));
        }
        ReaderRoute::Onboarding => {
            let onboarding = reader_onboarding(pack, &state.settings);
            body.push_str(&format!(
                "<h2>Welcome</h2><p>{} sources in {} groups. Choose a content \
                 language (fa, ps or en) and optionally a server URL.</p>",
                vtext(&onboarding["sources"]),
                onboarding["groups"].as_array().map(|g| g.len()).unwrap_or(0)
            ));
            if let Some(groups) = onboarding["groups"].as_array() {
                body.push_str("<ul>");
                for group in groups {
                    body.push_str(&format!("<li>{}</li>", vtext(group)));
                }
                body.push_str("</ul>");
            }
        }
        ReaderRoute::More | ReaderRoute::About => {
            body.push_str(
                "<h2>About</h2><p>Afghanistan News reader: stories from registered \
                 sources with attribution and original links. Breaking notifications, \
                 saved stories and offline reading work in this web reader; install it \
                 from the browser menu for an app-like experience.</p>",
            );
        }
    }
    body.push_str("</main>");
    Ok(reader_page("Afghanistan News", &body))
}

// ---------------------------------------------------------------------------
// Wave-19 console / reader data APIs (JSON twins of the HTML surfaces,
// so the unified frontend/transport never re-implements decisions)
// ---------------------------------------------------------------------------

/// Every console mutation with the permission it requires — the
/// single catalog a frontend uses to enable/disable controls. The
/// dispatcher in [`ConsoleState::mutate`] enforces the same table.
pub const CONSOLE_ACTIONS: &[(&str, &str)] = &[
    ("feed.create", "feed_edit"),
    ("feed.update", "feed_edit"),
    ("feed.remove", "feed_disable"),
    ("feed.test", "feed_test"),
    ("article.create", "breaking"),
    ("article.update", "breaking"),
    ("article.delete", "breaking"),
    ("article.review", "breaking"),
    ("article.review_bulk", "breaking"),
    ("article.duplicate_check", "view"),
    ("cluster.merge", "breaking"),
    ("cluster.split", "breaking"),
    ("opml.import_dryrun", "import_dryrun"),
    ("opml.import_commit", "import_commit"),
    ("push.preview", "view"),
    ("push.send", "push_send"),
    ("user.upsert", "users"),
    ("user.disable", "users"),
    ("user.enable", "users"),
    ("activation.plan", "view"),
];

impl ConsoleState {
    /// Console data API: one view's data plus the view/action
    /// catalog with this role's allow flags, and honest FCM mode.
    pub fn data_api(
        &self,
        claims: &SessionClaims,
        view: &str,
        params: &Value,
        now_ms: u128,
    ) -> Result<Value, ApiError> {
        let data = self.view(claims, view, params, now_ms)?;
        Ok(json!({
            "view": view,
            "views": CONSOLE_VIEWS,
            "role": claims.role,
            "actions": CONSOLE_ACTIONS.iter().map(|(action, permission)| json!({
                "action": action,
                "permission": permission,
                "allowed": can(&claims.role, permission),
            })).collect::<Vec<_>>(),
            "fcm": {
                "configured": self.fcm_configured,
                "mode": if self.fcm_configured { "CONFIGURED" } else { "DRY_RUN" },
            },
            "data": data,
        }))
    }
}

fn reader_settings_json(state: &ReaderState) -> Value {
    let s = &state.settings;
    json!({
        "language": s.language,
        "theme": s.theme,
        "textScale": s.text_scale,
        "dataSaver": s.data_saver,
        "cacheBudgetBytes": s.cache_budget_bytes,
        "serverUrl": s.server_url,
        "topics": s.topics,
        "followedProvince": s.followed_province,
    })
}

fn reader_state_json(state: &ReaderState, now_ms: u128) -> Value {
    json!({
        "settings": reader_settings_json(state),
        "savedIds": state.saved_ids,
        "readIds": state.read_ids,
        "recentSearches": state.recent_searches,
        "offlineIds": state.offline_ids,
        "onboarded": state.onboarded,
        "notificationsSeenMs": state.notifications_seen_ms,
        "syncPlan": state.sync_plan(now_ms),
        "pwa": {
            "manifest": "/reader/manifest.webmanifest",
            "serviceWorker": "/reader/service-worker.js",
            "offline": "/reader/offline",
            "icon": "/reader/icon.svg",
        },
    })
}

/// Reader data API: the JSON twin of [`render_reader_html`] for
/// every route. Article text is data (fa/ps/en); keys/labels are
/// English. Unknown/non-public articles are 404, never leaked.
pub fn reader_data(
    db: &NewsDb,
    pack: &FeedPack,
    state: &ReaderState,
    route: &ReaderRoute,
    now_ms: u128,
) -> Result<Value, ApiError> {
    state.settings.validate()?;
    let route_name = match route {
        ReaderRoute::Home => "home",
        ReaderRoute::Afghanistan => "afghanistan",
        ReaderRoute::World => "world",
        ReaderRoute::Categories => "categories",
        ReaderRoute::More => "more",
        ReaderRoute::Article(_) => "article",
        ReaderRoute::Province(_) => "province",
        ReaderRoute::Category(_) => "category",
        ReaderRoute::Search(_) => "search",
        ReaderRoute::Saved => "saved",
        ReaderRoute::Provinces => "provinces",
        ReaderRoute::Sources => "sources",
        ReaderRoute::Notifications => "notifications",
        ReaderRoute::Settings => "settings",
        ReaderRoute::About => "about",
        ReaderRoute::Onboarding => "onboarding",
    };
    let data = match route {
        ReaderRoute::Home | ReaderRoute::Afghanistan | ReaderRoute::World => {
            let home = home_with_topics(
                db,
                state.settings.followed_province.as_deref(),
                Some(&state.settings.language),
                &state.settings.topics,
            );
            match route {
                ReaderRoute::Afghanistan => json!({ "items": home["latestAfghanistan"] }),
                ReaderRoute::World => json!({ "items": home["world"] }),
                _ => home,
            }
        }
        ReaderRoute::Categories => categories(),
        ReaderRoute::Category(category) => search_articles_ranked(
            db,
            &format!("category:{category}"),
            Some(category),
            Some(&state.settings.language),
            30,
        )?,
        ReaderRoute::Article(id) => {
            let article = db
                .get(id)
                .filter(|a| a.is_public_at(now_ms))
                .ok_or_else(|| ApiError::not_found(format!("article {id} not found")))?;
            let mut item = article_json(db, article);
            item["fullText"] = json!(article
                .full_text
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(&article.summary));
            item["saved"] = json!(state.saved_ids.iter().any(|saved| saved == id));
            item["deepLink"] = json!(format!("app://article/{id}"));
            json!({
                "article": item,
                "related": crate::api::related_articles(db, id, 5)?["items"],
            })
        }
        ReaderRoute::Province(province) => {
            crate::api::province_articles(db, province, None, 30)?
        }
        ReaderRoute::Provinces => provinces(db),
        ReaderRoute::Sources => sources_registry(db, pack),
        ReaderRoute::Saved => {
            let items: Vec<Value> = state
                .saved_ids
                .iter()
                .filter_map(|id| db.get(id))
                .filter(|a| a.is_public_at(now_ms))
                .map(|a| article_json(db, a))
                .collect();
            json!({
                "items": items,
                "savedCount": state.saved_ids.len(),
                "offlineCount": state.offline_ids.len(),
                "cacheBudgetBytes": state.settings.cache_budget_bytes,
            })
        }
        ReaderRoute::Search(query) => {
            let results = if query.trim().is_empty() {
                json!({ "items": [] })
            } else {
                search_articles_ranked(db, query, None, Some(&state.settings.language), 30)?
            };
            json!({
                "query": query,
                "recentSearches": state.recent_searches,
                "items": results["items"],
            })
        }
        ReaderRoute::Notifications => {
            let inbox = notifications(db, state.notifications_seen_ms, 50);
            let unread = inbox["items"].as_array().map(|a| a.len()).unwrap_or(0);
            json!({ "items": inbox["items"], "unread": unread })
        }
        ReaderRoute::Settings => reader_settings_json(state),
        ReaderRoute::Onboarding => reader_onboarding(pack, &state.settings),
        ReaderRoute::More | ReaderRoute::About => json!({
            "about": "Afghanistan News reader: stories from registered sources with attribution and original links.",
            "sections": ["home", "afghanistan", "world", "categories", "saved", "search",
                         "provinces", "sources", "notifications", "settings"],
        }),
    };
    Ok(json!({
        "route": route_name,
        "state": reader_state_json(state, now_ms),
        "data": data,
    }))
}

/// Reader mutation API (the `data-action` forms' JSON twin).
/// Unknown actions and invalid payloads fail closed with no state
/// change; settings updates validate the whole merged result
/// before applying any field.
pub fn reader_action(
    state: &mut ReaderState,
    action: &str,
    payload: &Value,
    now_ms: u128,
) -> Result<Value, ApiError> {
    let req_id = |key: &str| -> Result<String, ApiError> {
        let id = payload[key].as_str().unwrap_or_default().trim().to_string();
        if id.is_empty()
            || id.len() > 128
            || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err(ApiError::invalid(format!("{key} must be a valid article id")));
        }
        Ok(id)
    };
    match action {
        "reader.toggle_saved" => {
            let id = req_id("id")?;
            let saved = state.toggle_saved(&id);
            Ok(json!({ "id": id, "saved": saved, "savedCount": state.saved_ids.len() }))
        }
        "reader.mark_read" => {
            let id = req_id("id")?;
            state.mark_read(&id);
            Ok(json!({ "id": id, "readCount": state.read_ids.len() }))
        }
        "reader.search" => {
            let query = payload["q"].as_str().unwrap_or_default();
            if query.trim().is_empty() || query.chars().count() > 200 {
                return Err(ApiError::invalid("search query must be 1..=200 characters"));
            }
            state.record_search(query);
            Ok(json!({ "recentSearches": state.recent_searches }))
        }
        "reader.notifications_seen" => {
            state.notifications_seen_ms = now_ms;
            Ok(json!({ "notificationsSeenMs": now_ms }))
        }
        "reader.onboarded" => {
            state.onboarded = true;
            state.last_sync_ms = now_ms;
            Ok(json!({ "onboarded": true }))
        }
        "reader.settings" => {
            let mut next = state.settings.clone();
            if let Some(v) = payload["language"].as_str() {
                next.language = v.to_string();
            }
            if let Some(v) = payload["theme"].as_str() {
                next.theme = v.to_string();
            }
            if let Some(v) = payload["textScale"].as_f64() {
                next.text_scale = v;
            }
            if let Some(v) = payload["dataSaver"].as_bool() {
                next.data_saver = v;
            }
            if let Some(v) = payload["cacheBudgetBytes"].as_u64() {
                next.cache_budget_bytes = v;
            }
            if payload.get("serverUrl").is_some() {
                next.server_url = match payload["serverUrl"].as_str() {
                    Some(url) if !url.trim().is_empty() => Some(validate_server_url(url)?),
                    _ => None,
                };
            }
            if let Some(topics) = payload["topics"].as_array() {
                if topics.len() > 32 {
                    return Err(ApiError::invalid("at most 32 topics"));
                }
                next.topics = topics
                    .iter()
                    .filter_map(|t| t.as_str())
                    .map(|t| t.trim().to_ascii_lowercase())
                    .filter(|t| {
                        !t.is_empty()
                            && t.len() <= 64
                            && t.chars()
                                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                    })
                    .collect();
            }
            if payload.get("followedProvince").is_some() {
                next.followed_province = payload["followedProvince"]
                    .as_str()
                    .map(|p| p.trim().to_ascii_lowercase())
                    .filter(|p| !p.is_empty());
            }
            next.validate()?;
            state.settings = next;
            Ok(json!({ "settings": reader_settings_json(state) }))
        }
        other => Err(ApiError::invalid(format!("unknown reader action {other:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundled::bundled_pack;
    use crate::store::ArticleInput;

    fn claims(role: &str) -> SessionClaims {
        SessionClaims { username: "editor".into(), role: role.into(), expires_unix: 9_999_999_999 }
    }

    fn seeded_state() -> ConsoleState {
        let mut state = ConsoleState::new(NewsDb::new(), bundled_pack());
        state
            .db
            .create_article(
                &ArticleInput {
                    title: "Kabul <script>alert(1)</script> road reopened".into(),
                    summary: Some("Road summary".into()),
                    original_url: "https://example.com/road".into(),
                    source_name: Some("Example News".into()),
                    category_id: Some("afghanistan".into()),
                    province_id: Some("kabul".into()),
                    language: Some("en".into()),
                    image_url: None,
                    author: None,
                    full_text: Some(
                        "First paragraph with enough words about the reopened road and the                          crews who cleared it during the night for traffic in both directions.\n\n                         Second paragraph with more detail about officials, drivers, markets,                          schools, clinics, fuel, weather, and the next repair phase planned soon."
                            .into(),
                    ),
                    published_ms: None,
                    review_state: Some(crate::store::ReviewState::Published),
                    featured: Some(true),
                    is_breaking: Some(true),
                    publish_at_ms: None,
                    expire_at_ms: None,
                },
                1_700_000_000_000,
            )
            .unwrap();
        state
    }

    #[test]
    fn user_store_auth_roles_and_lockout_guard() {
        let mut users = AdminUserStore::new();
        assert!(users.seed_super_admin("Admin", "correct horse battery", 1000).unwrap());
        assert!(!users.seed_super_admin("other", "correct horse battery", 1000).unwrap());
        let session = users.authenticate("admin", "correct horse battery").unwrap();
        assert_eq!(session.role, "SUPER_ADMIN");
        // Wrong password / unknown user: same 401.
        assert_eq!(users.authenticate("admin", "wrong password").unwrap_err().status, 401);
        assert_eq!(users.authenticate("ghost", "correct horse battery").unwrap_err().status, 401);
        // Short password and unknown role refused.
        assert!(users.upsert("ed", "short", "EDITOR", 1000).is_err());
        assert!(users.upsert("ed", "long enough password", "ROOT", 1000).is_err());
        users.upsert("ed", "long enough password", "EDITOR", 1000).unwrap();
        // Last super admin cannot be disabled; editor can.
        assert!(users.set_disabled("admin", true, 2000).is_err());
        users.set_disabled("ed", true, 2000).unwrap();
        assert_eq!(users.authenticate("ed", "long enough password").unwrap_err().status, 401);
        // List and JSON round-trip never expose the password.
        let list = users.list().to_string();
        assert!(!list.contains("correct horse") && !list.contains("password_hash"));
        let restored = AdminUserStore::from_json(&users.to_json().unwrap()).unwrap();
        assert!(restored.authenticate("admin", "correct horse battery").is_ok());
    }

    #[test]
    fn console_mutations_role_checked_and_audited() {
        let mut state = seeded_state();
        let now = 1_700_000_100_000;
        // Viewer cannot create feeds or send push; denial is audited.
        let viewer = claims("VIEWER");
        assert_eq!(
            state
                .mutate(&viewer, "feed.create", &json!({"title": "X", "xml_url": "https://example.com/feed.xml"}), now)
                .unwrap_err()
                .status,
            403
        );
        assert!(state.audit.entries.iter().any(|e| e.action == "feed.create:denied"));
        // Source manager adds a feed; duplicate is 409.
        let manager = claims("SOURCE_MANAGER");
        let feed = json!({"title": "Example Feed", "xml_url": "https://example.com/feed.xml", "language": "en"});
        state.mutate(&manager, "feed.create", &feed, now).unwrap();
        assert_eq!(state.mutate(&manager, "feed.create", &feed, now).unwrap_err().status, 409);
        // Editor reviews an article and previews push; send is DRY_RUN.
        let editor = claims("EDITOR");
        let created = state
            .mutate(
                &editor,
                "article.create",
                &json!({"title": "New editorial story", "originalUrl": "https://example.com/story"}),
                now,
            )
            .unwrap();
        let id = created["id"].as_str().unwrap().to_string();
        let reviewed = state
            .mutate(&editor, "article.review", &json!({"id": id, "state": "published"}), now)
            .unwrap();
        assert_eq!(reviewed["reviewState"], "published");
        let preview = state
            .mutate(&editor, "push.preview", &json!({"topic": "breaking", "title": "Hi"}), now)
            .unwrap();
        assert_eq!(preview["audience"], 0);
        let sent = state
            .mutate(
                &editor,
                "push.send",
                &json!({"topic": "breaking", "title": "Hi", "confirm": true}),
                now,
            )
            .unwrap();
        assert_eq!(sent["status"], "DRY_RUN", "no FCM credentials, honest dry-run");
        // Unknown action refused; OPML dry-run writes nothing to pack.
        assert!(state.mutate(&editor, "feed.explode", &json!({}), now).is_err());
        let before = state.pack.feeds.len();
        let opml = "<opml version=\"2.0\"><head><title>T</title></head><body>\
                    <outline text=\"F\" title=\"F\" xmlUrl=\"https://example.org/rss.xml\"/></body></opml>";
        let dry = state
            .mutate(&manager, "opml.import_dryrun", &json!({"opml": opml, "version": "v-test"}), now)
            .unwrap();
        assert_eq!(dry["dryRun"], true);
        assert_eq!(state.pack.feeds.len(), before, "dry-run must not commit");
        assert_eq!(state.imports.records.len(), 1);
        // Views: users view is super-admin only.
        assert!(state.view(&editor, "users", &json!({}), now).is_err());
        assert!(state.view(&claims("SUPER_ADMIN"), "users", &json!({}), now).is_ok());
        assert!(state.view(&viewer, "dashboard", &json!({}), now).is_ok());
    }

    #[test]
    fn console_html_views_render_escaped() {
        let state = seeded_state();
        for view in CONSOLE_VIEWS {
            let html = render_console_html(&state, &claims("SUPER_ADMIN"), view, 1_700_000_100_000)
                .unwrap_or_else(|e| panic!("view {view}: {}", e.message));
            assert!(html.contains("News editorial console"), "{view}");
            assert!(!html.contains("<script>alert"), "{view} must escape data");
        }
        let feeds = render_console_html(&state, &claims("VIEWER"), "feeds", 1).unwrap();
        assert!(feeds.contains("data-action=\"feed.create\""));
    }

    #[test]
    fn reader_state_saved_search_cache_sync() {
        let state = seeded_state();
        let article_id = state.db.articles[0].id.clone();
        let mut reader = ReaderState::new();
        assert!(reader.toggle_saved(&article_id));
        assert_eq!(reader.offline_ids.len(), 1);
        assert!(!reader.toggle_saved(&article_id));
        assert!(reader.offline_ids.is_empty());
        reader.toggle_saved(&article_id);
        reader.record_search("Kabul road");
        reader.record_search("Kabul road");
        assert_eq!(reader.recent_searches.len(), 1);
        reader.settings.cache_budget_bytes = 10;
        let evicted = reader.prune_cache(&state.db);
        assert_eq!(evicted, vec![article_id.clone()]);
        assert_eq!(reader.saved_ids, vec![article_id], "bookmark survives eviction");
        let plan = reader.sync_plan(1_700_000_000_000);
        assert_eq!(plan["refreshDue"], true);
        assert_eq!(plan["intervalsMinutes"]["refresh"], 30);
        let restored = ReaderState::from_json(&reader.to_json().unwrap()).unwrap();
        assert_eq!(restored.saved_ids.len(), 1);
        // Settings validation.
        let mut bad = ReaderSettings::default();
        bad.server_url = Some("http://example.com".into());
        assert!(bad.validate().is_err());
        bad.server_url = Some("http://127.0.0.1:8080".into());
        assert!(bad.validate().is_ok());
        bad.text_scale = 3.0;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn reader_routes_and_html() {
        assert_eq!(
            parse_reader_route("app://article/abc-123").unwrap(),
            ReaderRoute::Article("abc-123".into())
        );
        assert_eq!(
            parse_reader_route("/reader/search?q=Kabul+road").unwrap(),
            ReaderRoute::Search("Kabul road".into())
        );
        assert_eq!(parse_reader_route("app://saved").unwrap(), ReaderRoute::Saved);
        assert!(parse_reader_route("/reader/article/../etc").is_err());
        assert!(parse_reader_route("/reader/nope").is_err());

        let state = seeded_state();
        let mut reader = ReaderState::new();
        reader.settings.language = "en".into();
        let article_id = state.db.articles[0].id.clone();
        reader.toggle_saved(&article_id);
        for route in [
            ReaderRoute::Home,
            ReaderRoute::Afghanistan,
            ReaderRoute::World,
            ReaderRoute::Categories,
            ReaderRoute::Saved,
            ReaderRoute::Provinces,
            ReaderRoute::Sources,
            ReaderRoute::Notifications,
            ReaderRoute::Settings,
            ReaderRoute::About,
            ReaderRoute::Onboarding,
            ReaderRoute::Article(article_id.clone()),
            ReaderRoute::Search("Kabul".into()),
        ] {
            let html = render_reader_html(&state.db, &state.pack, &reader, &route, 1_700_000_100_000)
                .unwrap_or_else(|e| panic!("route {route:?}: {}", e.message));
            assert!(html.contains("Afghanistan News"), "{route:?}");
            assert!(!html.contains("<script>alert"), "{route:?} must escape data");
        }
        let article_html = render_reader_html(
            &state.db,
            &state.pack,
            &reader,
            &ReaderRoute::Article(article_id),
            1_700_000_100_000,
        )
        .unwrap();
        assert!(article_html.contains("Read original"));
        assert!(article_html.contains("Second paragraph with more detail"));
        // PWA surfaces.
        assert_eq!(reader_manifest()["display"], "standalone");
        let worker = reader_service_worker(&["abc-123".into(), "../evil".into()]);
        assert!(worker.contains("/reader/article/abc-123"));
        assert!(!worker.contains("evil"));
        // Onboarding over the bundled pack.
        let onboarding = reader_onboarding(&state.pack, &reader.settings);
        assert_eq!(onboarding["sources"], 7);
    }

    #[test]
    fn console_and_reader_data_apis() {
        let state = seeded_state();
        let now = 1_700_000_100_000;
        // Console data API: catalog with role allow-flags + FCM mode.
        let viewer = state.data_api(&claims("VIEWER"), "dashboard", &json!({}), now).unwrap();
        assert_eq!(viewer["fcm"]["mode"], "DRY_RUN");
        let actions = viewer["actions"].as_array().unwrap();
        assert_eq!(actions.len(), CONSOLE_ACTIONS.len());
        let push_send = actions.iter().find(|a| a["action"] == "push.send").unwrap();
        assert_eq!(push_send["allowed"], false);
        let editor = state.data_api(&claims("EDITOR"), "feeds", &json!({}), now).unwrap();
        let push_send = editor["actions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["action"] == "push.send")
            .unwrap()
            .clone();
        assert_eq!(push_send["allowed"], true);
        assert!(state.data_api(&claims("VIEWER"), "users", &json!({}), now).is_err());
        assert!(state.data_api(&claims("EDITOR"), "nope", &json!({}), now).is_err());

        // Reader data API over every route shape.
        let mut reader = ReaderState::new();
        reader.settings.language = "en".into();
        let article_id = state.db.articles[0].id.clone();
        for route in [
            ReaderRoute::Home,
            ReaderRoute::Afghanistan,
            ReaderRoute::World,
            ReaderRoute::Categories,
            ReaderRoute::Saved,
            ReaderRoute::Provinces,
            ReaderRoute::Sources,
            ReaderRoute::Notifications,
            ReaderRoute::Settings,
            ReaderRoute::About,
            ReaderRoute::Onboarding,
            ReaderRoute::Article(article_id.clone()),
            ReaderRoute::Search("Kabul".into()),
        ] {
            let data = reader_data(&state.db, &state.pack, &reader, &route, now)
                .unwrap_or_else(|e| panic!("route {route:?}: {}", e.message));
            assert_eq!(data["state"]["pwa"]["manifest"], "/reader/manifest.webmanifest");
        }
        let article = reader_data(
            &state.db,
            &state.pack,
            &reader,
            &ReaderRoute::Article(article_id.clone()),
            now,
        )
        .unwrap();
        assert_eq!(article["data"]["article"]["deepLink"], format!("app://article/{article_id}"));
        assert!(reader_data(
            &state.db,
            &state.pack,
            &reader,
            &ReaderRoute::Article("missing-id".into()),
            now
        )
        .is_err());

        // Reader actions: save/search/settings round-trip, invalid
        // settings change nothing, unknown action refused.
        let saved = reader_action(&mut reader, "reader.toggle_saved", &json!({ "id": article_id }), now).unwrap();
        assert_eq!(saved["saved"], true);
        reader_action(&mut reader, "reader.search", &json!({ "q": "Kabul road" }), now).unwrap();
        assert_eq!(reader.recent_searches.len(), 1);
        let updated = reader_action(
            &mut reader,
            "reader.settings",
            &json!({ "theme": "dark", "textScale": 1.2, "topics": ["Economy", "bad topic!"] }),
            now,
        )
        .unwrap();
        assert_eq!(updated["settings"]["theme"], "dark");
        assert_eq!(reader.settings.topics, vec!["economy".to_string()]);
        assert!(reader_action(
            &mut reader,
            "reader.settings",
            &json!({ "serverUrl": "http://example.com" }),
            now
        )
        .is_err());
        assert_eq!(reader.settings.theme, "dark", "failed update changed nothing");
        assert!(reader_action(&mut reader, "reader.explode", &json!({}), now).is_err());
        assert!(reader_action(&mut reader, "reader.toggle_saved", &json!({ "id": "../x" }), now).is_err());
        reader_action(&mut reader, "reader.notifications_seen", &json!({}), now).unwrap();
        assert_eq!(reader.notifications_seen_ms, now);
    }
}
