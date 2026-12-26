//! Wave-20 mobile API: the transport-agnostic HTTP surface the PWA
//! reader (and a future TWA/APK wrapper) talks to.
//!
//! One dispatcher, [`MobileApi::handle`], maps
//! `(method, path?query, headers, body)` to
//! `(status, headers, JSON body)` over the existing contract
//! handlers in [`crate::api`] — the transport layer (unified binary
//! HTTP server) only has to forward bytes, it re-implements no
//! decisions. Covered:
//!
//! * `GET /v1/mobile/bootstrap` — everything a fresh install needs
//!   in one call: server config, feed-pack version, push channels
//!   (Web Push VAPID public key when configured, FCM availability),
//!   topic catalogue, languages. No secret ever leaves here.
//! * Reads: `home`, `articles` (cursor page + filters),
//!   `articles/{id}`, `articles/{id}/related`, `search`,
//!   `categories`, `provinces`, `sources`, `trending`,
//!   `notifications?since=` (breaking inbox / poll fallback when
//!   push is unavailable), `health`. GETs carry a strong `ETag`
//!   and honour `If-None-Match` with 304, so a phone on a slow
//!   Afghan mobile link revalidates in one round trip.
//! * Push registration, one shape for both channels:
//!   `POST /v1/mobile/push/subscribe` with
//!   `{"channel":"web-push","subscription":{endpoint,keys:{p256dh,auth}},"topics":[...]}`
//!   (PWA, no Firebase) or
//!   `{"channel":"fcm","token":"...","platform":"ANDROID","topics":[...]}`
//!   (future APK/TWA). `DELETE /v1/mobile/push/subscribe/{id}`
//!   unregisters either channel; `GET /v1/mobile/push/status`
//!   reports honest configured/audience state.
//!
//! Errors use the contract envelope `{error:{code,message,
//! requestId,details}}`; unknown routes 404, wrong method 405 with
//! `Allow`, oversized/invalid bodies 413/400. Query values are
//! percent-decoded; ids are validated before they reach handlers.

use crate::api::{
    categories, etag_for, feed_pack_version, get_article, home, if_none_match_matches,
    list_articles, notifications, provinces, push_topic_for, related_articles, search_articles,
    opportunities, server_config_for, sources, trending, ApiError, PushRegisterRequest,
    PushRegistry,
};
use crate::store::{ArticleQuery, NewsDb};
use crate::webpush::{WebPushRegistry, WebPushSubscription};
use serde_json::{json, Value};

pub const MAX_MOBILE_BODY_BYTES: usize = 64 * 1024;

/// Static configuration the dispatcher answers from. Built by the
/// transport from operator env (VAPID keys / FCM credentials live
/// in their own modules; only public facts cross into here).
#[derive(Debug, Clone, Default)]
pub struct MobileApi {
    /// VAPID public key (base64url) when Web Push is configured.
    pub vapid_public_key: Option<String>,
    pub fcm_configured: bool,
    pub feed_pack_version: Option<String>,
    pub feed_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MobileResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// JSON body; `Value::Null` for 304.
    pub body: Value,
}

impl MobileResponse {
    fn json(status: u16, body: Value, cache_control: &str) -> MobileResponse {
        MobileResponse {
            status,
            headers: vec![
                ("Content-Type".into(), "application/json; charset=utf-8".into()),
                ("Cache-Control".into(), cache_control.into()),
            ],
            body,
        }
    }
    fn error(error: &ApiError, request_id: &str) -> MobileResponse {
        MobileResponse::json(error.status, error.envelope(request_id), "no-store")
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Push topics a client may subscribe to (province topics are
/// `province-{id}`; the catalogue names the pattern, provinces
/// themselves come from `GET /v1/mobile/provinces`).
pub fn push_topic_catalogue() -> Value {
    // Exactly the topics validate_push_topics accepts: breaking,
    // jobs, tenders, every other category id, province-{id}.
    let mut topics = vec![
        json!({ "id": "breaking", "label": "Breaking news" }),
        json!({ "id": "jobs", "label": "Jobs" }),
        json!({ "id": "tenders", "label": "Tenders" }),
    ];
    for (id, label, _fa, _ps) in crate::classify::category_refs() {
        if !matches!(*id, "breaking" | "jobs" | "tender") {
            topics.push(json!({ "id": id, "label": label }));
        }
    }
    topics.push(json!({
        "id": "province-{provinceId}",
        "label": "Province news (replace {provinceId})"
    }));
    json!(topics)
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => match u8::from_str_radix(
                std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""),
                16,
            ) {
                Ok(value) => {
                    out.push(value);
                    i += 3;
                }
                Err(_) => {
                    out.push(bytes[i]);
                    i += 1;
                }
            },
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct Query(Vec<(String, String)>);

impl Query {
    fn parse(raw: &str) -> Query {
        Query(
            raw.split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| match pair.split_once('=') {
                    Some((k, v)) => (percent_decode(k), percent_decode(v)),
                    None => (percent_decode(pair), String::new()),
                })
                .collect(),
        )
    }
    fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    fn limit(&self, default: usize) -> Result<usize, ApiError> {
        match self.get("limit") {
            None => Ok(default),
            Some(raw) => raw
                .parse::<usize>()
                .map(|n| n.clamp(1, 100))
                .map_err(|_| ApiError::invalid("limit must be a positive integer")),
        }
    }
    fn u128_param(&self, name: &str, default: u128) -> Result<u128, ApiError> {
        match self.get(name) {
            None => Ok(default),
            Some(raw) => raw
                .parse::<u128>()
                .map_err(|_| ApiError::invalid(format!("{name} must be an integer (ms)"))),
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

impl MobileApi {
    pub fn bootstrap(&self, db: &NewsDb, webpush: &WebPushRegistry, fcm: &PushRegistry) -> Value {
        json!({
            "apiVersion": 1,
            "server": server_config_for(db, self.feed_pack_version.as_deref()),
            "feedPack": feed_pack_version(self.feed_pack_version.as_deref(), self.feed_count),
            "languages": ["fa", "ps", "en"],
            "push": self.push_status(webpush, fcm),
            "reader": {
                "startUrl": "/reader/",
                "manifest": "/reader/manifest.webmanifest",
                "serviceWorker": "/reader/service-worker.js",
                "offline": "/reader/offline",
            },
        })
    }

    pub fn push_status(&self, webpush: &WebPushRegistry, fcm: &PushRegistry) -> Value {
        json!({
            "webPush": {
                "configured": self.vapid_public_key.is_some(),
                "vapidPublicKey": self.vapid_public_key,
                "subscriptions": webpush.len(),
                "breakingAudience": webpush.audience_count("breaking"),
            },
            "fcm": {
                "configured": self.fcm_configured,
                "registrations": fcm.len(),
                "breakingAudience": fcm.audience("breaking"),
            },
            "topics": push_topic_catalogue(),
            "subscribeUrl": "/v1/mobile/push/subscribe",
        })
    }

    /// Dispatch one mobile API request. `headers` are matched
    /// case-insensitively; only `If-None-Match` is consulted.
    #[allow(clippy::too_many_arguments)]
    pub fn handle(
        &self,
        db: &NewsDb,
        webpush: &mut WebPushRegistry,
        fcm: &mut PushRegistry,
        method: &str,
        raw_path: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
        now_ms: u128,
        request_id: &str,
    ) -> MobileResponse {
        let method = method.to_ascii_uppercase();
        let (path, query_raw) = match raw_path.split_once('?') {
            Some((path, query)) => (path, query),
            None => (raw_path, ""),
        };
        let path = if path.len() > 1 { path.trim_end_matches('/') } else { path };
        let query = Query::parse(query_raw);
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();

        // Route table: (segments pattern, allowed methods).
        let route: Option<&[&str]> = match segments.as_slice() {
            ["v1", "mobile", "bootstrap"] => Some(&["GET"]),
            ["v1", "mobile", "health"] => Some(&["GET"]),
            ["v1", "mobile", "home"] => Some(&["GET"]),
            ["v1", "mobile", "articles"] => Some(&["GET"]),
            ["v1", "mobile", "articles", _] => Some(&["GET"]),
            ["v1", "mobile", "articles", _, "related"] => Some(&["GET"]),
            ["v1", "mobile", "search"] => Some(&["GET"]),
            ["v1", "mobile", "categories"] => Some(&["GET"]),
            ["v1", "mobile", "provinces"] => Some(&["GET"]),
            ["v1", "mobile", "sources"] => Some(&["GET"]),
            ["v1", "mobile", "trending"] => Some(&["GET"]),
            ["v1", "mobile", "notifications"] => Some(&["GET"]),
            ["v1", "mobile", "opportunities"] => Some(&["GET"]),
            ["v1", "mobile", "push", "status"] => Some(&["GET"]),
            ["v1", "mobile", "push", "subscribe"] => Some(&["POST"]),
            ["v1", "mobile", "push", "subscribe", _] => Some(&["DELETE"]),
            _ => None,
        };
        let Some(allowed) = route else {
            return MobileResponse::error(
                &ApiError::not_found(format!("unknown mobile route {path}")),
                request_id,
            );
        };
        if !allowed.contains(&method.as_str()) {
            let mut response = MobileResponse::error(
                &ApiError {
                    status: 405,
                    code: "METHOD_NOT_ALLOWED",
                    message: format!("{method} is not allowed on {path}"),
                },
                request_id,
            );
            response.headers.push(("Allow".into(), allowed.join(", ")));
            return response;
        }

        let result: Result<(Value, &'static str), ApiError> = (|| {
            match segments.as_slice() {
                ["v1", "mobile", "bootstrap"] => {
                    Ok((self.bootstrap(db, webpush, fcm), "public, max-age=300"))
                }
                ["v1", "mobile", "health"] => {
                    let stats = db.stats();
                    Ok((
                        json!({
                            "ok": true,
                            "articles": stats.total,
                            "sources": stats.sources,
                            "breaking": stats.breaking,
                            "push": {
                                "webPushConfigured": self.vapid_public_key.is_some(),
                                "fcmConfigured": self.fcm_configured,
                            },
                        }),
                        "no-store",
                    ))
                }
                ["v1", "mobile", "home"] => Ok((
                    home(db, query.get("province"), query.get("language")),
                    "public, max-age=60",
                )),
                ["v1", "mobile", "articles"] => {
                    let article_query = ArticleQuery {
                        category_id: query.get("category").map(str::to_string),
                        province_id: query.get("province").map(str::to_string),
                        source_id: query.get("source").map(str::to_string),
                        language: query.get("language").map(str::to_string),
                        breaking_only: matches!(query.get("breaking"), Some("1" | "true")),
                        since_ms: match query.get("since") {
                            Some(_) => Some(query.u128_param("since", 0)?),
                            None => None,
                        },
                        limit: query.limit(30)?,
                        cursor: query.get("cursor").map(str::to_string),
                        ..Default::default()
                    };
                    Ok((list_articles(db, &article_query)?, "public, max-age=60"))
                }
                ["v1", "mobile", "articles", id] => {
                    if !valid_id(id) {
                        return Err(ApiError::invalid("invalid article id"));
                    }
                    Ok((get_article(db, id)?, "public, max-age=300"))
                }
                ["v1", "mobile", "articles", id, "related"] => {
                    if !valid_id(id) {
                        return Err(ApiError::invalid("invalid article id"));
                    }
                    Ok((related_articles(db, id, query.limit(10)?)?, "public, max-age=300"))
                }
                ["v1", "mobile", "search"] => Ok((
                    search_articles(
                        db,
                        query.get("q").unwrap_or_default(),
                        query.get("category"),
                        query.get("language"),
                        query.get("cursor").map(str::to_string),
                        query.limit(30)?,
                    )?,
                    "public, max-age=60",
                )),
                ["v1", "mobile", "categories"] => Ok((categories(), "public, max-age=3600")),
                ["v1", "mobile", "provinces"] => Ok((provinces(db), "public, max-age=300")),
                ["v1", "mobile", "sources"] => Ok((sources(db), "public, max-age=300")),
                ["v1", "mobile", "trending"] => {
                    let hours = query
                        .get("hours")
                        .map(|raw| {
                            raw.parse::<u32>()
                                .map_err(|_| ApiError::invalid("hours must be a positive integer"))
                        })
                        .transpose()?
                        .unwrap_or(24)
                        .clamp(1, 24 * 30);
                    Ok((trending(db, hours, query.limit(20)?, now_ms)?, "public, max-age=120"))
                }
                ["v1", "mobile", "notifications"] => Ok((
                    notifications(db, query.u128_param("since", 0)?, query.limit(20)?),
                    "no-store",
                )),
                ["v1", "mobile", "opportunities"] => Ok((
                    opportunities(db, query.get("kind"), query.get("language"), query.limit(30)?)?,
                    "public, max-age=60",
                )),
                ["v1", "mobile", "push", "status"] => {
                    Ok((self.push_status(webpush, fcm), "no-store"))
                }
                ["v1", "mobile", "push", "subscribe"] => {
                    Ok((self.subscribe(webpush, fcm, body, now_ms)?, "no-store"))
                }
                ["v1", "mobile", "push", "subscribe", id] => {
                    if !valid_id(id) {
                        return Err(ApiError::invalid("invalid subscription id"));
                    }
                    let removed = webpush.unsubscribe(id) || fcm.unregister(id);
                    if removed {
                        Ok((json!({ "unsubscribed": true, "id": id }), "no-store"))
                    } else {
                        Err(ApiError::not_found("subscription not found"))
                    }
                }
                _ => unreachable!("route table and dispatch agree"),
            }
        })();

        match result {
            Err(error) => MobileResponse::error(&error, request_id),
            Ok((body, cache_control)) => {
                if method == "GET" && cache_control != "no-store" {
                    let etag = etag_for(&body);
                    let if_none_match = headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("if-none-match"))
                        .map(|(_, v)| v.as_str());
                    if if_none_match_matches(if_none_match, &etag) {
                        return MobileResponse {
                            status: 304,
                            headers: vec![
                                ("ETag".into(), etag),
                                ("Cache-Control".into(), cache_control.into()),
                            ],
                            body: Value::Null,
                        };
                    }
                    let mut response = MobileResponse::json(200, body, cache_control);
                    response.headers.push(("ETag".into(), etag));
                    response
                } else {
                    MobileResponse::json(200, body, cache_control)
                }
            }
        }
    }

    fn subscribe(
        &self,
        webpush: &mut WebPushRegistry,
        fcm: &mut PushRegistry,
        body: Option<&[u8]>,
        now_ms: u128,
    ) -> Result<Value, ApiError> {
        let body = body.unwrap_or_default();
        if body.len() > MAX_MOBILE_BODY_BYTES {
            return Err(ApiError {
                status: 413,
                code: "PAYLOAD_TOO_LARGE",
                message: "request body is too large".into(),
            });
        }
        let value: Value = serde_json::from_slice(body)
            .map_err(|_| ApiError::invalid("request body must be JSON"))?;
        // Topics, when present, must be an array of strings: a
        // malformed shape is a 400, not a silent default-to-breaking
        // subscription the user never asked for.
        let topics: Vec<String> = match value.get("topics") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => {
                let mut topics = Vec::with_capacity(items.len());
                for item in items {
                    match item.as_str() {
                        Some(topic) => topics.push(topic.to_string()),
                        None => {
                            return Err(ApiError::invalid("topics must be an array of strings"));
                        }
                    }
                }
                topics
            }
            Some(_) => return Err(ApiError::invalid("topics must be an array of strings")),
        };
        let language = match value.get("language") {
            None | Some(Value::Null) => None,
            Some(Value::String(lang)) => Some(lang.as_str()),
            Some(_) => return Err(ApiError::invalid("language must be a string (fa|ps|en)")),
        };
        match value["channel"].as_str() {
            Some("web-push") => {
                if self.vapid_public_key.is_none() {
                    // Honest refusal: subscribing to a channel the
                    // server cannot send on would strand the user.
                    return Err(ApiError {
                        status: 503,
                        code: "PUSH_NOT_CONFIGURED",
                        message: "web push is not configured on this server".into(),
                    });
                }
                let subscription = &value["subscription"];
                let endpoint = subscription["endpoint"].as_str().unwrap_or_default();
                let p256dh = subscription["keys"]["p256dh"].as_str().unwrap_or_default();
                let auth = subscription["keys"]["auth"].as_str().unwrap_or_default();
                let sub = WebPushSubscription::validate(
                    endpoint, p256dh, auth, &topics, language, now_ms,
                )
                .map_err(ApiError::invalid)?;
                let view = webpush.subscribe(sub).map_err(ApiError::invalid)?;
                Ok(json!({
                    "channel": "web-push",
                    "subscriptionId": view["subscriptionId"],
                    "topics": view["topics"],
                }))
            }
            Some("fcm") => {
                let request = PushRegisterRequest {
                    token: value["token"].as_str().unwrap_or_default().to_string(),
                    platform: value["platform"].as_str().map(str::to_string),
                    app_version: value["appVersion"].as_str().map(str::to_string),
                    language: language.map(str::to_string),
                    topics,
                };
                let view = fcm.register(&request, now_ms)?;
                Ok(json!({
                    "channel": "fcm",
                    "registrationId": view["registrationId"],
                    "topics": view["topics"],
                    "configured": self.fcm_configured,
                }))
            }
            _ => Err(ApiError::invalid("channel must be \"web-push\" or \"fcm\"")),
        }
    }
}

/// Topic a breaking article should be pushed to on both channels
/// (re-exported so the transport/worker has one import site).
pub fn breaking_topic(article: &crate::store::Article) -> String {
    push_topic_for(article)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::seed_fixtures;
    use crate::webpush::generate_vapid_keys;

    const NOW: u128 = 1_700_000_000_000;

    fn setup() -> (NewsDb, MobileApi, WebPushRegistry, PushRegistry) {
        let mut db = NewsDb::new();
        seed_fixtures(&mut db, NOW);
        let (keys, _) = generate_vapid_keys("mailto:news@example.org").unwrap();
        let api = MobileApi {
            vapid_public_key: Some(keys.public_key_b64url()),
            fcm_configured: false,
            feed_pack_version: Some("v0.1".into()),
            feed_count: 7,
        };
        (db, api, WebPushRegistry::new(), PushRegistry::new())
    }

    fn call(
        api: &MobileApi,
        db: &NewsDb,
        wp: &mut WebPushRegistry,
        fcm: &mut PushRegistry,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
    ) -> MobileResponse {
        api.handle(db, wp, fcm, method, path, &[], body, NOW, "req-test")
    }

    #[test]
    fn bootstrap_and_reads_with_etag() {
        let (db, api, mut wp, mut fcm) = setup();
        let boot = call(&api, &db, &mut wp, &mut fcm, "GET", "/v1/mobile/bootstrap", None);
        assert_eq!(boot.status, 200);
        assert_eq!(boot.body["push"]["webPush"]["configured"], true);
        assert!(boot.body["push"]["webPush"]["vapidPublicKey"].as_str().unwrap().len() > 80);
        assert_eq!(boot.body["push"]["fcm"]["configured"], false);
        assert_eq!(boot.body["reader"]["manifest"], "/reader/manifest.webmanifest");

        for path in [
            "/v1/mobile/home",
            "/v1/mobile/articles?limit=5",
            "/v1/mobile/categories",
            "/v1/mobile/provinces",
            "/v1/mobile/sources",
            "/v1/mobile/trending?hours=24",
            "/v1/mobile/notifications?since=0",
            "/v1/mobile/health",
            "/v1/mobile/push/status",
        ] {
            let response = call(&api, &db, &mut wp, &mut fcm, "GET", path, None);
            assert_eq!(response.status, 200, "{path}: {}", response.body);
        }
        // Article detail + related via a real seeded id.
        let list = call(&api, &db, &mut wp, &mut fcm, "GET", "/v1/mobile/articles?limit=1", None);
        let id = list.body["items"][0]["id"].as_str().unwrap().to_string();
        let detail = call(&api, &db, &mut wp, &mut fcm, "GET", &format!("/v1/mobile/articles/{id}"), None);
        assert_eq!(detail.status, 200);
        assert_eq!(detail.body["id"], id);
        // ETag revalidation -> 304 with no body.
        let etag = detail.header("ETag").unwrap().to_string();
        let revalidated = api.handle(
            &db, &mut wp, &mut fcm, "GET", &format!("/v1/mobile/articles/{id}"),
            &[("If-None-Match".into(), etag)], None, NOW, "req-test",
        );
        assert_eq!(revalidated.status, 304);
        assert_eq!(revalidated.body, Value::Null);
        // Search needs q; percent-decoding works.
        assert_eq!(call(&api, &db, &mut wp, &mut fcm, "GET", "/v1/mobile/search", None).status, 400);
        let search = call(&api, &db, &mut wp, &mut fcm, "GET", "/v1/mobile/search?q=Kabul%20road", None);
        assert_eq!(search.status, 200);
    }

    #[test]
    fn push_subscribe_both_channels_and_unsubscribe() {
        let (db, api, mut wp, mut fcm) = setup();
        let web_body = json!({
            "channel": "web-push",
            "subscription": {
                "endpoint": "https://push.example.net/push/abc123",
                "keys": {
                    "p256dh": "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
                    "auth": "BTBZMqHH6r4Tts7J_aSIgg"
                }
            },
            "topics": ["breaking", "province-kabul"],
            "language": "fa"
        })
        .to_string();
        let subscribed = call(&api, &db, &mut wp, &mut fcm, "POST", "/v1/mobile/push/subscribe", Some(web_body.as_bytes()));
        assert_eq!(subscribed.status, 200, "{}", subscribed.body);
        assert_eq!(wp.audience_count("province-kabul"), 1);
        let sub_id = subscribed.body["subscriptionId"].as_str().unwrap().to_string();

        let fcm_body = json!({
            "channel": "fcm", "token": "device-token-1234567890",
            "platform": "ANDROID", "topics": ["breaking"]
        })
        .to_string();
        let registered = call(&api, &db, &mut wp, &mut fcm, "POST", "/v1/mobile/push/subscribe", Some(fcm_body.as_bytes()));
        assert_eq!(registered.status, 200, "{}", registered.body);
        assert_eq!(registered.body["configured"], false, "honest: FCM not configured");
        let reg_id = registered.body["registrationId"].as_str().unwrap().to_string();

        let status = call(&api, &db, &mut wp, &mut fcm, "GET", "/v1/mobile/push/status", None);
        assert_eq!(status.body["webPush"]["breakingAudience"], 1);
        assert_eq!(status.body["fcm"]["breakingAudience"], 1);

        for id in [sub_id, reg_id] {
            let removed = call(&api, &db, &mut wp, &mut fcm, "DELETE", &format!("/v1/mobile/push/subscribe/{id}"), None);
            assert_eq!(removed.status, 200);
            let again = call(&api, &db, &mut wp, &mut fcm, "DELETE", &format!("/v1/mobile/push/subscribe/{id}"), None);
            assert_eq!(again.status, 404);
        }
    }

    #[test]
    fn errors_are_enveloped_and_honest() {
        let (db, mut api, mut wp, mut fcm) = setup();
        // Unknown route / wrong method / bad JSON / bad channel.
        let unknown = call(&api, &db, &mut wp, &mut fcm, "GET", "/v1/mobile/nope", None);
        assert_eq!(unknown.status, 404);
        assert_eq!(unknown.body["error"]["requestId"], "req-test");
        let wrong = call(&api, &db, &mut wp, &mut fcm, "POST", "/v1/mobile/home", None);
        assert_eq!(wrong.status, 405);
        assert_eq!(wrong.header("Allow"), Some("GET"));
        assert_eq!(
            call(&api, &db, &mut wp, &mut fcm, "POST", "/v1/mobile/push/subscribe", Some(b"not json")).status,
            400
        );
        assert_eq!(
            call(&api, &db, &mut wp, &mut fcm, "POST", "/v1/mobile/push/subscribe", Some(br#"{"channel":"sms"}"#)).status,
            400
        );
        let big = vec![b'x'; MAX_MOBILE_BODY_BYTES + 1];
        assert_eq!(
            call(&api, &db, &mut wp, &mut fcm, "POST", "/v1/mobile/push/subscribe", Some(&big)).status,
            413
        );
        // Web-push subscribe refused honestly when unconfigured.
        api.vapid_public_key = None;
        let body = json!({
            "channel": "web-push",
            "subscription": { "endpoint": "https://push.example.net/x",
                "keys": { "p256dh": "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
                          "auth": "BTBZMqHH6r4Tts7J_aSIgg" } }
        })
        .to_string();
        let refused = call(&api, &db, &mut wp, &mut fcm, "POST", "/v1/mobile/push/subscribe", Some(body.as_bytes()));
        assert_eq!(refused.status, 503);
        assert_eq!(refused.body["error"]["code"], "PUSH_NOT_CONFIGURED");
        // Traversal-ish id refused before handlers.
        assert_eq!(
            call(&api, &db, &mut wp, &mut fcm, "GET", "/v1/mobile/articles/..%2Fsecret", None).status,
            400
        );
    }

    #[test]
    fn wave21_bogus_push_topic_rejected_and_opportunities_route() {
        let (db, api, mut wp, mut fcm) = setup();
        for body in [
            json!({"channel": "fcm", "token": "device-token-1234567890",
                   "topics": ["breaking", "bogus-topic-xyz"]}),
            json!({"channel": "web-push",
                   "subscription": {"endpoint": "https://push.example.net/push/abc123",
                       "keys": {"p256dh": "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
                                "auth": "BTBZMqHH6r4Tts7J_aSIgg"}},
                   "topics": ["bogus-topic-xyz"]}),
            json!({"channel": "fcm", "token": "device-token-1234567890",
                   "topics": "breaking"}),
            json!({"channel": "fcm", "token": "device-token-1234567890",
                   "topics": [42]}),
        ] {
            let resp = call(&api, &db, &mut wp, &mut fcm, "POST",
                            "/v1/mobile/push/subscribe", Some(body.to_string().as_bytes()));
            assert_eq!(resp.status, 400, "{body}: {}", resp.body);
        }
        assert_eq!(wp.len(), 0);
        assert_eq!(fcm.len(), 0);
        // Catalogue names exactly what validation accepts.
        let status = call(&api, &db, &mut wp, &mut fcm, "GET", "/v1/mobile/push/status", None);
        let ids: Vec<&str> = status.body["topics"].as_array().unwrap().iter()
            .map(|t| t["id"].as_str().unwrap()).collect();
        assert!(ids.contains(&"tenders") && ids.contains(&"economy"), "{ids:?}");
        // Opportunities route answers honestly (seeded fixtures have
        // no open postings: total 0, not an error or a fake list).
        let opps = call(&api, &db, &mut wp, &mut fcm, "GET",
                        "/v1/mobile/opportunities?kind=tenders", None);
        assert_eq!(opps.status, 200, "{}", opps.body);
        assert_eq!(opps.body["kind"], "tenders");
        let boot = call(&api, &db, &mut wp, &mut fcm, "GET", "/v1/mobile/bootstrap", None);
        assert!(boot.body["server"]["counts"]["jobs"].is_number(), "{}", boot.body);
    }
}
