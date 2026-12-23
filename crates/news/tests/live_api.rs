//! Live proof (wave 9, lane E): local mock feed server -> tracked
//! ingest with retry -> public + editorial API surface end to end.
use std::io::{Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use unified_news::api;
use unified_news::fetch::{CircuitBreaker, DomainRateLimiter, FetchOptions, RetryPolicy};
use unified_news::opml::FeedPack;
use unified_news::pipeline::{ingest_url_tracked, FeedState, PollTier};
use unified_news::store::{ArticleQuery, FeedMeta, NewsDb};

const FA_FEED: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>FA</title>
<item><title>سیلاب شدید در هرات ۱۲ کشته برجا گذاشت</title><link>https://fa.example.af/1</link>
<description>تیم های نجات به هرات اعزام شدند</description></item>
<item><title>کرکت افغانستان در کابل پیروز شد</title><link>https://fa.example.af/2</link>
<description>مسابقه بزرگ</description></item>
</channel></rss>"#;
const EN_FEED: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>EN</title>
<item><title>Floods hit Herat city center today</title><link>https://en.example.af/1</link>
<description>Rescue teams deployed to Herat, 12 killed</description></item>
</channel></rss>"#;

fn serve() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let flaky_hits = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let flaky_hits = flaky_hits.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, extra, body) = if req.contains("/flaky.xml")
                    && flaky_hits.fetch_add(1, Ordering::SeqCst) == 0
                {
                    ("429 Too Many Requests", "Retry-After: 0\r\n", String::new())
                } else if req.contains("/en.xml") {
                    ("200 OK", "ETag: \"en1\"\r\n", EN_FEED.to_string())
                } else {
                    ("200 OK", "ETag: \"fa1\"\r\n", FA_FEED.to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/rss+xml\r\n{extra}Content-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            });
        }
    });
    format!("http://{addr}")
}

#[test]
fn live_mock_feed_to_editorial_api() {
    let base = serve();
    let opts = FetchOptions { allow_private: true, ..Default::default() };
    let retry = RetryPolicy {
        max_attempts: 3,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(10),
        jitter_seed: 0,
    };
    let mut db = NewsDb::new();
    let mut breaker = CircuitBreaker::new(6, 300_000);
    let mut limiter = DomainRateLimiter::new(600);
    let now = unified_core::now_ms();
    let mut states = Vec::new();
    for (path, source, lang) in [
        ("/fa.xml", "FA Source", "fa"),
        ("/en.xml", "EN Source", "en"),
        ("/flaky.xml", "Flaky FA", "fa"), // 429 first, retry succeeds; same items dedup
    ] {
        let url = format!("{base}{path}");
        let meta = FeedMeta {
            source_name: source.into(),
            language: Some(lang.into()),
            feed_url: url.clone(),
            ..Default::default()
        };
        let mut state = FeedState::new(&url);
        let result = ingest_url_tracked(
            &mut db, &url, &meta, &opts, &mut state, PollTier::Normal,
            &retry, &mut breaker, &mut limiter, now,
        );
        println!("{path}: ok={} attempts={} report={:?} health={}",
            result.ok, result.attempts, result.report, state.health);
        assert!(result.ok, "{path}: {:?}", result.error);
        if path == "/flaky.xml" {
            assert!(result.attempts >= 2, "429 must be retried");
            assert_eq!(result.report.inserted, 0, "same fa items deduped");
        }
        states.push(state);
    }
    assert_eq!(db.len(), 3);

    // Public API + fa/ps search depth.
    let page = api::list_articles(&db, &ArticleQuery::default()).unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 3);
    let hits = api::search_articles(&db, "سیلاب در هرات", None, None, None, 30).unwrap();
    assert_eq!(hits["items"].as_array().unwrap().len(), 2, "fa query matches fa+en Herat floods");
    let hits = api::search_articles(&db, "12 کشته", None, None, None, 30).unwrap();
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    let facets = api::search_facets(&db, "herat").unwrap();
    assert_eq!(facets["total"], 2);
    let clusters = api::list_clusters(&db, 1, 20);
    println!("clusters: {clusters}");
    assert!(!clusters["items"].as_array().unwrap().is_empty());
    let report = api::dedup_report(&db, 10);
    assert_eq!(report["totalArticles"], 3);

    // Editorial CRUD + review through the API.
    let req: api::ArticleCreateRequest = serde_json::from_value(serde_json::json!({
        "title": "اعلامیه رسمی تازه از هرات منتشر شد",
        "originalUrl": "https://editorial.example.af/notice-1",
        "provinceId": "herat", "language": "fa"
    })).unwrap();
    let created = api::create_article(&mut db, &req, now).unwrap();
    let id = created["id"].as_str().unwrap().to_string();
    assert!(api::get_article(&db, &id).is_err(), "pending invisible");
    api::review_article(&mut db, &id, "approved", Some("verified".into()), now).unwrap();
    assert!(api::get_article(&db, &id).is_ok(), "approved visible");

    // OPML import/export round-trip with the live feed URLs.
    let mut pack = FeedPack::default();
    let opml = format!(
        r#"<opml><head><title>Live</title></head><body>
        <outline text="افغانستان" categoryKey="afghanistan">
          <outline text="FA" xmlUrl="{base}/fa.xml" language="fa"/>
          <outline text="EN" xmlUrl="{base}/en.xml" language="en"/>
        </outline></body></opml>"#
    );
    let imported = api::opml_import(&mut pack, &opml, false).unwrap();
    assert_eq!(imported["added"], 2);
    let exported = api::opml_export(&pack);
    let mut pack2 = FeedPack::default();
    api::opml_import(&mut pack2, exported["opml"].as_str().unwrap(), false).unwrap();
    assert_eq!(pack, pack2);

    // Feed health / retry visibility.
    let health = api::feed_health(&states, &|_| PollTier::Normal, now);
    println!("health: {health}");
    assert_eq!(health["total"], 3);
    assert!(health["items"].as_array().unwrap().iter()
        .all(|i| i["health"] == "HEALTHY" && i["hasValidators"] == true));
    let detail = api::feed_health_detail(&states[2], PollTier::Normal, now);
    assert!(detail["retry"]["nextDelayIfFailsAgainMs"].as_u64().unwrap() > 0);
}
