//! Wave-20 news scenario (lane E): live bundled sources through the
//! production pipeline, mobile API over the ingested store, native
//! Web Push subscribe -> encrypt -> mock-deliver -> receiver-decrypt
//! round-trip, PWA asset table, dropped-by-design accounting.
//! Candidate feeds that failed probing in wave 15 (Pajhwok,
//! TOLOnews) are re-probed live and reported honestly; they are
//! bundled only if a future change verifies them, never on hope.
//!
//! Run: cargo run -j2 -p unified-news --example wave20_mobile_push_live
//! (needs network for the live source probe; everything else local)

use unified_news::api::PushRegistry;
use unified_news::bundled::{bundled_pack, probe_bundled_health};
use unified_news::fetch::{CircuitBreaker, DomainRateLimiter, FetchOptions, RetryPolicy};
use unified_news::mobile::MobileApi;
use unified_news::pipeline::{ingest_url_tracked, FeedState, PollTier};
use unified_news::pwa::{apk_packaging_plan, pwa_assets};
use unified_news::store::{FeedMeta, NewsDb};
use unified_news::webpush::{
    b64url_encode, decrypt_payload, generate_vapid_keys, notification_payload,
    p256_public_from_scalar, MockWebPushTransport, Urgency, WebPushDelivery, WebPushRegistry,
};

fn main() {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(1_700_000_000_000);
    let now_unix = (now_ms / 1000) as i64;

    // 1) Live sources: bundled pack through the production pipeline.
    let mut db = NewsDb::new();
    let mut states: Vec<FeedState> = Vec::new();
    let health = probe_bundled_health(&mut db, &mut states, &FetchOptions::default(), now_ms);
    let sources_ok = health.iter().filter(|row| row.ok).count();
    let articles = db.articles.len();

    // 2) Re-probe wave-15 dead candidates; report, do not bundle.
    let candidates = [
        ("Pajhwok", "https://pajhwok.com/feed/", "en"),
        ("TOLOnews", "https://tolonews.com/rss.xml", "en"),
        ("8am.media", "https://8am.media/feed/", "fa"),
        ("Bakhtar News", "https://bakhtarnews.af/feed/", "fa"),
    ];
    let mut candidate_rows = Vec::new();
    for (title, url, language) in candidates {
        let meta = FeedMeta {
            source_name: title.into(),
            category_key: None,
            language: Some(language.into()),
            scope: Some("afghanistan".into()),
            feed_url: url.into(),
            priority: 3,
            official_realtime: false,
        };
        let mut state = FeedState::new(url);
        let mut breaker = CircuitBreaker::new(3, 5 * 60 * 1000);
        let mut limiter = DomainRateLimiter::new(30);
        let result = ingest_url_tracked(
            &mut db,
            url,
            &meta,
            &FetchOptions::default(),
            &mut state,
            PollTier::Normal,
            &RetryPolicy { max_attempts: 1, ..Default::default() },
            &mut breaker,
            &mut limiter,
            now_ms,
        );
        candidate_rows.push(serde_json::json!({
            "title": title, "url": url, "status": result.status, "ok": result.ok,
            "itemsSeen": result.report.seen, "inserted": result.report.inserted,
            "error": result.error,
        }));
    }

    // 3) VAPID identity + a generated receiver (browser stand-in).
    let (keys, _exported_for_operator_secret_store) =
        generate_vapid_keys("mailto:news@example.org").unwrap();
    let receiver_scalar: [u8; 32] = {
        let mut scalar = [0u8; 32];
        // Deterministic example receiver; real receivers are browsers
        // generating their own keypair inside PushManager.
        scalar[31] = 0x2a;
        scalar[30] = 0x11;
        scalar
    };
    let receiver_public = p256_public_from_scalar(&receiver_scalar).unwrap();
    let receiver_auth = [7u8; 16];

    // 4) Mobile API: bootstrap, subscribe (web-push), reads, ETag.
    let pack = bundled_pack();
    let api = MobileApi {
        vapid_public_key: Some(keys.public_key_b64url()),
        fcm_configured: false,
        feed_pack_version: Some("v0.1".into()),
        feed_count: pack.feeds.len(),
    };
    let mut webpush = WebPushRegistry::new();
    let mut fcm = PushRegistry::new();
    let call = |api: &MobileApi,
                db: &NewsDb,
                wp: &mut WebPushRegistry,
                fcm: &mut PushRegistry,
                method: &str,
                path: &str,
                body: Option<&[u8]>| {
        api.handle(db, wp, fcm, method, path, &[], body, now_ms, "wave20-example")
    };
    let bootstrap = call(&api, &db, &mut webpush, &mut fcm, "GET", "/v1/mobile/bootstrap", None);
    let subscribe_body = serde_json::json!({
        "channel": "web-push",
        "subscription": {
            "endpoint": "https://push.example.net/push/wave20-example",
            "keys": {
                "p256dh": b64url_encode(&receiver_public),
                "auth": b64url_encode(&receiver_auth),
            }
        },
        "topics": ["breaking"],
        "language": "en"
    })
    .to_string();
    let subscribed = call(
        &api, &db, &mut webpush, &mut fcm, "POST", "/v1/mobile/push/subscribe",
        Some(subscribe_body.as_bytes()),
    );
    let home = call(&api, &db, &mut webpush, &mut fcm, "GET", "/v1/mobile/home", None);
    let list = call(&api, &db, &mut webpush, &mut fcm, "GET", "/v1/mobile/articles?limit=5", None);
    let notifications =
        call(&api, &db, &mut webpush, &mut fcm, "GET", "/v1/mobile/notifications?since=0", None);
    let first = list.body["items"].as_array().and_then(|items| items.first()).cloned();
    let (article_id, title) = match &first {
        Some(item) => (
            item["id"].as_str().unwrap_or("art_example").to_string(),
            item["title"].as_str().unwrap_or("Breaking news").to_string(),
        ),
        None => ("art_example".into(), "Breaking news".into()),
    };

    // 5) Deliver one breaking notification to the subscriber via the
    //    mock transport, then decrypt receiver-side: the payload the
    //    service worker would render must round-trip exactly.
    let delivery = WebPushDelivery::new(Some(keys), MockWebPushTransport::new());
    delivery.transport().expect_status(201);
    let payload = notification_payload(&title, "Wave 20 live proof", &article_id, "breaking");
    let audience = webpush.audience("breaking");
    let outcome = audience.first().map(|sub| {
        delivery.deliver(sub, &payload, 3600, Urgency::High, Some("breaking"), now_unix)
    });
    // Re-encrypt the same payload to prove decryptability (the mock
    // transport intentionally does not retain ciphertext).
    let decrypt_ok = audience.first().is_some_and(|sub| {
        unified_news::webpush::encrypt_payload(sub, payload.to_string().as_bytes())
            .and_then(|body| {
                decrypt_payload(&body, &receiver_scalar, &receiver_public, &receiver_auth)
            })
            .is_ok_and(|opened| opened == payload.to_string().as_bytes())
    });

    // 6) PWA assets + dropped-by-design accounting.
    let assets = pwa_assets(&[]);
    let plan = apk_packaging_plan();
    let worker = assets
        .iter()
        .find(|asset| asset.path == "/reader/service-worker.js")
        .map(|asset| asset.body.clone())
        .unwrap_or_default();

    let mobile_ok = bootstrap.status == 200
        && subscribed.status == 200
        && home.status == 200
        && list.status == 200
        && notifications.status == 200;
    let push_ok = outcome.as_ref().is_some_and(|o| o.status_label() == "SENT") && decrypt_ok;
    let pwa_ok = assets.len() == 5
        && worker.contains("addEventListener('push'")
        && plan["droppedByDesign"].as_array().is_some_and(|rows| rows.len() == 3);
    // Live sources: at least half the bundled pack answering is the
    // honest bar for "live" in whatever network this runs on; the
    // per-source rows below say exactly which answered.
    let live_ok = sources_ok * 2 >= health.len() && articles > 0;
    let all_ok = mobile_ok && push_ok && pwa_ok && live_ok;

    println!(
        "{}",
        serde_json::json!({
            "liveSources": health.iter().map(|row| serde_json::json!({
                "title": row.title, "status": row.status, "ok": row.ok,
                "itemsSeen": row.items_seen, "inserted": row.inserted,
                "health": row.health, "error": row.error,
            })).collect::<Vec<_>>(),
            "sourcesOk": sources_ok,
            "sourcesTotal": health.len(),
            "articlesIngested": articles,
            "candidateReprobe": candidate_rows,
            "bootstrapPush": bootstrap.body["push"],
            "subscribed": subscribed.body,
            "homeStatus": home.status,
            "articlesListed": list.body["items"].as_array().map(|i| i.len()),
            "notifications": notifications.body["items"].as_array().map(|i| i.len()),
            "pushOutcome": outcome.as_ref().map(|o| o.to_json()),
            "pushDecryptRoundtrip": decrypt_ok,
            "pwaAssets": assets.iter().map(|a| a.path).collect::<Vec<_>>(),
            "droppedByDesign": plan["droppedByDesign"].as_array()
                .map(|rows| rows.iter().map(|r| r["original"].clone()).collect::<Vec<_>>()),
            "all_ok": all_ok,
        })
    );
    if !all_ok {
        std::process::exit(1);
    }
}
