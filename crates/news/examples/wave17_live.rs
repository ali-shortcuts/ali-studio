//! Wave 17 live news scenario (local only, v0.1).
//!
//! Bundled-sources health through the production tracked pipeline
//! (`probe_bundled_health`, all 7 sources), then the wave-17 admin
//! surface over the live store: dashboard, activation waves,
//! metrics, home with personal topics, and a push preview/send
//! dry-run decision. Persian/Pashto text is external data only;
//! every label printed here is English.
//!
//! Run: cargo run -j2 -p unified-news --example wave17_live
//! Exit code 0 only if at least the fa+ps bundled sources are
//! healthy and the admin shapes hold. A bundled source failing
//! live is reported in its row, never hidden. Prints one JSON
//! object.

use unified_news::admin::{
    activation_waves, dashboard, prometheus_metrics, ImportHistory, PushLedger,
    PushSendRequest,
};
use unified_news::api::{home_with_topics, PushRegisterRequest, PushRegistry};
use unified_news::bundled::{bundled_pack, probe_bundled_health};
use unified_news::fetch::FetchOptions;
use unified_news::pipeline::FeedState;
use unified_news::store::NewsDb;

fn main() {
    let opts = FetchOptions {
        timeout: std::time::Duration::from_secs(15),
        ..Default::default()
    };
    let now_ms = unified_core::now_ms();
    let mut db = NewsDb::new();
    let mut states: Vec<FeedState> = Vec::new();
    let rows = probe_bundled_health(&mut db, &mut states, &opts, now_ms);
    let healthy = rows.iter().filter(|r| r.ok && r.items_seen > 0).count();
    let fa_ps_ok = rows
        .iter()
        .filter(|r| r.language == "fa" || r.language == "ps")
        .all(|r| r.ok && r.items_seen > 0);

    // Admin surface over the live store.
    let pack = bundled_pack();
    let imports = ImportHistory::new();
    let mut ledger = PushLedger::new();
    let dash = dashboard(&db, &pack, &states, &imports, &ledger, now_ms);
    let waves = activation_waves(&pack);
    let metrics = prometheus_metrics(&db, &pack, &states, &ledger, now_ms);
    let home = home_with_topics(
        &db,
        Some("kabul"),
        None,
        &["economy".to_string(), "world".to_string()],
    );
    let mut registry = PushRegistry::new();
    let _ = registry.register(
        &PushRegisterRequest {
            token: "wave17-live-device-token".into(),
            platform: Some("ANDROID".into()),
            app_version: None,
            language: Some("fa".into()),
            topics: vec!["breaking".into()],
        },
        now_ms,
    );
    let req = PushSendRequest {
        article_id: db.articles.first().map(|a| a.id.clone()),
        topic: "breaking".into(),
        title: "Wave 17 live check".into(),
        body: "Dry-run decision only; nothing is sent.".into(),
        confirm: true,
    };
    let preview = ledger.preview(&registry, &req, now_ms);
    let send = ledger.send(&registry, &req, "wave17-live", false, now_ms);

    let checks_ok = fa_ps_ok
        && dash["feedsTotal"] == 7
        && dash["articlesTotal"].as_u64().unwrap_or(0) > 0
        && waves["items"][0]["enabledFeeds"] == 7
        && metrics.contains("afnews_feeds_total 7")
        && send.as_ref().map(|v| v["status"] == "DRY_RUN").unwrap_or(false);

    println!(
        "{}",
        serde_json::json!({
            "bundled": rows,
            "bundledHealthy": healthy,
            "bundledTotal": rows.len(),
            "articlesStored": db.len(),
            "dashboard": {
                "feedsTotal": dash["feedsTotal"],
                "articlesTotal": dash["articlesTotal"],
                "articlesLast24h": dash["articlesLast24h"],
                "feedsByHealth": dash["feedsByHealth"],
                "topFailingDomains": dash["topFailingDomains"],
            },
            "activationWave1Enabled": waves["items"][0]["enabledFeeds"],
            "homeSections": {
                "breaking": home["breaking"].as_array().map(|a| a.len()),
                "topStories": home["topStories"].as_array().map(|a| a.len()),
                "personalized": home["personalizedSections"].as_array().map(|a| a.len()),
            },
            "pushPreviewAudience": preview["audience"],
            "pushSendStatus": send.as_ref().map(|v| v["status"].clone()).unwrap_or(serde_json::Value::Null),
            "all_ok": checks_ok,
        })
    );
    if !checks_ok {
        std::process::exit(1);
    }
}
