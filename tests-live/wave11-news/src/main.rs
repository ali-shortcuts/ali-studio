//! Wave 11 news live proof: local adversarial fixture feed server ->
//! tracked ingest (retry/breaker/health) -> store/search/editorial,
//! plus a labeled fa/ps/en clustering corpus with precision/recall.
//! Prints one JSON evidence object; exits non-zero on any failure.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use unified_news::api;
use unified_news::fetch::{
    check_url, CircuitBreaker, DomainRateLimiter, FetchOptions, RetryPolicy,
};
use unified_news::opml::{parse_opml, FeedPack};
use unified_news::pipeline::{ingest_url_tracked, FeedState, PollTier};
use unified_news::simhash;
use unified_news::store::{ArticleQuery, FeedMeta, NewsDb};

const FA_FEED: &str = r#"<?xml version="1.0"?><rss><channel>
<item><title>سیلاب شدید در هرات دوازده کشته برجا گذاشت</title><link>/story/1</link>
<description>تیم های نجات به هرات اعزام شدند و 40 خانه ویران شد</description>
<pubDate>Mon, 21 Dec 2026 06:30:00 GMT</pubDate></item>
<item><title>کرکت افغانستان در کابل پیروز شد</title><link>https://fa.example.af/2</link>
<description>مسابقه بزرگ کرکت در کابل برگزار شد</description></item>
</channel></rss>"#;

const JSON_FEED: &str = r#"{"version":"https://jsonfeed.org/version/1.1","title":"EN",
"items":[{"id":"en-1","title":"Floods hit Herat city center today","url":"/en/1",
"summary":"Rescue teams deployed to Herat, 12 killed and forty homes destroyed",
"date_published":"2026-12-21T06:30:00Z"}]}"#;

fn hex_bytes(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn serve() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let flaky_hits = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let flaky_hits = flaky_hits.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let resp: Vec<u8> = match path.as_str() {
                    "/fa.xml" => format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nETag: \"fa1\"\r\nContent-Length: {}\r\n\r\n{FA_FEED}",
                        FA_FEED.len()
                    )
                    .into_bytes(),
                    "/feed.json" => format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/feed+json\r\nContent-Length: {}\r\n\r\n{JSON_FEED}",
                        JSON_FEED.len()
                    )
                    .into_bytes(),
                    "/gzip.xml" => {
                        // gzip of a one-item RSS (fixture bytes).
                        let gz = hex_bytes("1f8b08000000000002033d8d490a80300c00bfd21718bc4ac855bf5124b5c16ea4b9d8d78b0a5e676006b577c23dfa5238118a712634b1c4b40e69ae5bd5cb05add96dacde103e8949ca49d1acf50580271fe01833c28b11be0efc5d783637e2ec38126c000000");
                        let mut r = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\n\r\n",
                            gz.len()
                        )
                        .into_bytes();
                        r.extend_from_slice(&gz);
                        r
                    }
                    "/flaky.xml" => {
                        if flaky_hits.fetch_add(1, Ordering::SeqCst) == 0 {
                            b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 0\r\nContent-Length: 0\r\n\r\n".to_vec()
                        } else {
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: {}\r\n\r\n{FA_FEED}",
                                FA_FEED.len()
                            )
                            .into_bytes()
                        }
                    }
                    "/empty.xml" => {
                        let body = "<rss><channel><title>Empty</title></channel></rss>";
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        )
                        .into_bytes()
                    }
                    "/garbage.xml" => {
                        let body = "this is not a feed document at all";
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        )
                        .into_bytes()
                    }
                    "/loop-a" => b"HTTP/1.1 302 Found\r\nLocation: /loop-b\r\nContent-Length: 0\r\n\r\n".to_vec(),
                    "/loop-b" => b"HTTP/1.1 302 Found\r\nLocation: /loop-a\r\nContent-Length: 0\r\n\r\n".to_vec(),
                    "/huge.xml" => {
                        let body = format!("<rss><channel>{}</channel></rss>", "<item><title>Story from Herat today</title><link>https://e.af/x</link></item>".repeat(3000));
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        )
                        .into_bytes()
                    }
                    "/truncated.xml" => b"HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: 99999\r\n\r\n<rss><channel>".to_vec(),
                    _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
                };
                let _ = stream.write_all(&resp);
            });
        }
    });
    format!("http://{addr}")
}

struct Checks {
    passed: Vec<String>,
    failed: Vec<String>,
}
impl Checks {
    fn check(&mut self, name: &str, ok: bool, detail: String) {
        if ok {
            self.passed.push(format!("{name}: {detail}"));
        } else {
            self.failed.push(format!("{name}: {detail}"));
        }
    }
}

fn tracked(
    db: &mut NewsDb,
    base: &str,
    path: &str,
    source: &str,
    lang: &str,
    opts: &FetchOptions,
    breaker: &mut CircuitBreaker,
    limiter: &mut DomainRateLimiter,
    now: u128,
) -> (unified_news::pipeline::FeedRunResult, FeedState) {
    let url = format!("{base}{path}");
    let meta = FeedMeta {
        source_name: source.into(),
        language: Some(lang.into()),
        feed_url: url.clone(),
        ..Default::default()
    };
    let mut state = FeedState::new(&url);
    let retry = RetryPolicy {
        max_attempts: 3,
        base_delay: Duration::from_millis(1),
        max_delay: Duration::from_millis(20),
        jitter_seed: 7,
    };
    let result = ingest_url_tracked(
        db, &url, &meta, opts, &mut state, PollTier::Normal, &retry, breaker, limiter, now,
    );
    (result, state)
}

fn clustering_corpus(checks: &mut Checks) -> (f64, f64, usize) {
    // (title_a, body_a, lang_a, title_b, body_b, lang_b, same_story)
    let fa_flood = "سیلاب شدید در ولایت هرات خسارات گسترده به بار آورد و دست کم دوازده نفر جان باختند و چهل خانه ویران شد. مقام های محلی گفتند که تیم های نجات به مناطق آسیب دیده اعزام شده اند و راه های مواصلاتی چندین ولسوالی قطع شده است. باشندگان محل از کمبود آب آشامیدنی شکایت دارند.";
    let fa_flood_rewrite = "در هرات سیلاب خسارات گسترده به بار آورد و دوازده نفر جان باختند. تیم های نجات به مناطق آسیب دیده اعزام شده اند و راه های مواصلاتی ولسوالی ها قطع شده است. مقام های محلی از کمبود آب آشامیدنی و کمک فوری سخن گفتند.";
    let en_flood = "Floods swept through Herat province killing at least twelve people and destroying forty homes across several districts, local officials said. Rescue teams were dispatched to the worst hit areas where roads were cut off and drinking water ran short.";
    let ps_blast = "په کندهار کې چاودنه شوې ده او پنځه کسان وژل شوي دي. ځایي چارواکي وایي چې اته کسان ټپیان شوي او روغتون ته لېږدول شوي دي. امنیتي ځواکونو سیمه کلابنده کړې ده.";
    let en_blast = "An explosion in Kandahar killed five people and wounded eight others, local officials said. The injured were taken to hospital and security forces cordoned off the area after the blast.";
    let en_cricket = "Afghanistan cricket team defeated Ireland by six wickets in Kabul on Monday, chasing 240 runs with twelve balls remaining. The captain praised the young bowlers after the victory.";
    let fa_economy = "نرخ دلار در بازار کابل افزایش یافت و صرافان از نوسان بازار ارز خبر دادند. تاجران گفتند که قیمت مواد خوراکی نیز بالا رفته و مردم از گرانی شکایت دارند. بانک مرکزی از ثبات بازار سخن گفت.";
    let fa_quake = "زمین لرزه ای به بزرگی پنج درجه ولایت بدخشان را تکان داد و مردم از خانه ها بیرون شدند. مقام ها گفتند که تا کنون تلفاتی گزارش نشده اما چند خانه قدیمی آسیب دیده است.";
    let pairs: Vec<(&str, &str, &str, &str, &str, &str, bool)> = vec![
        // Same story.
        ("سیلاب در هرات", fa_flood, "fa", "خسارات سیلاب هرات", fa_flood_rewrite, "fa", true),
        ("سیلاب در هرات دوازده کشته", fa_flood, "fa", "Floods in Herat kill twelve", en_flood, "en", true),
        ("په کندهار کې چاودنه", ps_blast, "ps", "Kandahar explosion kills five", en_blast, "en", true),
        ("Afghanistan cricket wins in Kabul", en_cricket, "en",
         "Afghanistan beat Ireland in Kabul cricket match",
         "Afghanistan cricket team beat Ireland by six wickets in Kabul, chasing 240 runs. The captain praised the young bowlers and the victory delighted fans in the stadium.", "en", true),
        // Different stories.
        ("سیلاب در هرات", fa_flood, "fa", "زلزله در بدخشان", fa_quake, "fa", false),
        ("Floods in Herat", en_flood, "en", "Cricket in Kabul", en_cricket, "en", false),
        ("نرخ دلار در کابل", fa_economy, "fa", "سیلاب در هرات", fa_flood, "fa", false),
        ("په کندهار کې چاودنه", ps_blast, "ps", "Floods in Herat", en_flood, "en", false),
        ("Kandahar explosion", en_blast, "en", "Floods in Herat kill twelve", en_flood, "en", false),
        ("زلزله در بدخشان", fa_quake, "fa", "Floods in Herat", en_flood, "en", false),
    ];
    let (mut tp, mut fp, mut fn_) = (0usize, 0usize, 0usize);
    for (ta, ba, la, tb, bb, lb, same) in &pairs {
        let sim = simhash::compare(ta, ba, tb, bb);
        let body_match = sim.map(|s| s.same_story).unwrap_or(false);
        let provinces_a = unified_news::opml::provinces_in(&format!("{ta} {ba}"));
        let provinces_b = unified_news::opml::provinces_in(&format!("{tb} {bb}"));
        let cross = simhash::cross_language_match(
            ta, ba, la, &provinces_a, tb, bb, lb, &provinces_b,
        )
        .is_some();
        let title_match = unified_news::normalize::near_duplicate_title(
            &unified_news::normalize::normalized_title(ta),
            &unified_news::normalize::normalized_title(tb),
        );
        let predicted = body_match || cross || title_match;
        let toks_a: std::collections::HashSet<String> =
            simhash::content_tokens(&format!("{ta} {ba}")).into_iter().collect();
        let toks_b: std::collections::HashSet<String> =
            simhash::content_tokens(&format!("{tb} {bb}")).into_iter().collect();
        let token_containment = toks_a.intersection(&toks_b).count() as f64
            / toks_a.len().min(toks_b.len()).max(1) as f64;
        match (predicted, *same) {
            (true, true) => tp += 1,
            (true, false) => fp += 1,
            (false, true) => fn_ += 1,
            (false, false) => {}
        }
        checks.check(
            "corpus-pair",
            predicted == *same,
            format!("{ta:?} vs {tb:?} predicted={predicted} same={same} body={body_match} cross={cross} title={title_match} sim={sim:?} token_containment={token_containment:.2}"),
        );
    }
    let precision = if tp + fp == 0 { 1.0 } else { tp as f64 / (tp + fp) as f64 };
    let recall = if tp + fn_ == 0 { 1.0 } else { tp as f64 / (tp + fn_) as f64 };
    (precision, recall, pairs.len())
}

fn main() {
    let mut checks = Checks { passed: Vec::new(), failed: Vec::new() };
    let base = serve();
    let opts = FetchOptions { allow_private: true, ..Default::default() };
    let now = unified_core::now_ms();
    let mut db = NewsDb::new();
    let mut breaker = CircuitBreaker::new(6, 300_000);
    let mut limiter = DomainRateLimiter::new(600);

    // SSRF alternate spellings (no network).
    for url in [
        "http://2130706433/feed",
        "http://0x7f000001/feed",
        "http://0177.0.0.1/feed",
        "http://[64:ff9b::7f00:1]/feed",
        "http://trusted.example@127.0.0.1/feed",
    ] {
        checks.check("ssrf", check_url(url, false).is_err(), url.to_string());
    }

    let (r, state) = tracked(&mut db, &base, "/fa.xml", "FA", "fa", &opts, &mut breaker, &mut limiter, now);
    checks.check("fa-feed", r.ok && r.report.inserted == 2, format!("{r:?}"));
    checks.check(
        "relative-link",
        db.articles.iter().any(|a| a.original_url.ends_with("/story/1")
            && a.original_url.starts_with("http://")),
        db.articles.iter().map(|a| a.original_url.clone()).collect::<Vec<_>>().join(","),
    );
    checks.check("fa-health", state.health == "HEALTHY", state.health.clone());

    let (r, _) = tracked(&mut db, &base, "/feed.json", "EN", "en", &opts, &mut breaker, &mut limiter, now);
    checks.check("json-feed", r.ok && r.report.inserted == 1, format!("{r:?}"));

    let (r, _) = tracked(&mut db, &base, "/gzip.xml", "GZ", "en", &opts, &mut breaker, &mut limiter, now);
    checks.check("gzip-feed", r.ok && r.report.inserted == 1, format!("{r:?}"));

    let (r, _) = tracked(&mut db, &base, "/flaky.xml", "Flaky", "fa", &opts, &mut breaker, &mut limiter, now);
    checks.check(
        "flaky-retry",
        r.ok && r.attempts >= 2 && r.report.inserted == 0,
        format!("attempts={} inserted={}", r.attempts, r.report.inserted),
    );

    let (r, state) = tracked(&mut db, &base, "/empty.xml", "Empty", "en", &opts, &mut breaker, &mut limiter, now);
    checks.check(
        "empty-feed",
        r.ok && r.warning.as_deref() == Some("empty_feed") && state.health == "EMPTY",
        format!("warning={:?} health={}", r.warning, state.health),
    );

    let (r, _) = tracked(&mut db, &base, "/garbage.xml", "Garbage", "en", &opts, &mut breaker, &mut limiter, now);
    checks.check(
        "malformed-feed",
        r.ok && r.warning.as_deref() == Some("malformed_feed"),
        format!("warning={:?}", r.warning),
    );

    let (r, state) = tracked(&mut db, &base, "/loop-a", "Loop", "en", &opts, &mut breaker, &mut limiter, now);
    checks.check(
        "redirect-loop",
        !r.ok && r.attempts == 1 && r.error.as_deref().unwrap_or("").contains("redirect loop"),
        format!("error={:?} health={}", r.error, state.health),
    );

    let small_opts = FetchOptions { max_bytes: 4096, ..opts.clone() };
    let (r, _) = tracked(&mut db, &base, "/huge.xml", "Huge", "en", &small_opts, &mut breaker, &mut limiter, now);
    checks.check(
        "huge-payload",
        !r.ok && r.error.as_deref().unwrap_or("").contains("too large"),
        format!("error={:?}", r.error),
    );

    let (r, _) = tracked(&mut db, &base, "/truncated.xml", "Trunc", "en", &opts, &mut breaker, &mut limiter, now);
    checks.check(
        "truncated-body",
        !r.ok && r.error.as_deref().unwrap_or("").contains("truncated"),
        format!("error={:?} attempts={}", r.error, r.attempts),
    );

    // Search syntax over the live-ingested store.
    let hits = api::search_articles(&db, "\"floods hit Herat\"", None, None, None, 30).unwrap();
    checks.check(
        "search-phrase",
        hits["items"].as_array().map(|a| a.len()).unwrap_or(0) == 1,
        format!("{hits}"),
    );
    let hits = api::search_articles(&db, "herat -cricket", None, None, None, 30).unwrap();
    let n = hits["items"].as_array().map(|a| a.len()).unwrap_or(0);
    checks.check("search-exclusion", n >= 1, format!("hits={n}"));

    // OPML import flags SSRF-blocked feeds; export round-trips.
    let mut pack = FeedPack::default();
    let opml = format!(
        "<opml><body><outline text=\"F\" categoryKey=\"afghanistan\">\
         <outline text=\"FA\" xmlUrl=\"https://fa.example.af/feed.xml\" language=\"fa\"/>\
         <outline text=\"Local\" xmlUrl=\"http://127.0.0.1/feed\"/></outline></body></opml>"
    );
    let imported = api::opml_import(&mut pack, &opml, false).unwrap();
    checks.check(
        "opml-blocked",
        imported["blocked"] == 1 && imported["added"] == 2,
        format!("{imported}"),
    );
    let exported = api::opml_export(&pack);
    let roundtrip = parse_opml(exported["opml"].as_str().unwrap());
    checks.check("opml-roundtrip", roundtrip == pack, format!("{roundtrip:?}"));

    // Editorial schedule + audit through the API.
    let req: api::ArticleCreateRequest = serde_json::from_value(serde_json::json!({
        "title": "Embargoed official notice from Herat",
        "originalUrl": "https://editorial.example.af/notice-9",
        "provinceId": "herat", "language": "en", "publish": true,
        "publishAtMs": now + 3600_000
    }))
    .unwrap();
    let created = api::create_article(&mut db, &req, now).unwrap();
    let id = created["id"].as_str().unwrap().to_string();
    checks.check(
        "editorial-embargo",
        api::get_article(&db, &id).is_err()
            && created["editHistory"].as_array().map(|a| a.len()).unwrap_or(0) >= 2,
        format!("publishAt={}", created["publishAt"]),
    );

    let (precision, recall, corpus_pairs) = clustering_corpus(&mut checks);

    let evidence = serde_json::json!({
        "passed": checks.passed.len(),
        "failed": checks.failed,
        "checks": checks.passed,
        "articles": db.len(),
        "clusteringCorpus": {
            "pairs": corpus_pairs,
            "precision": precision,
            "recall": recall,
        },
    });
    println!("{}", serde_json::to_string_pretty(&evidence).unwrap());
    if !checks.failed.is_empty() {
        std::process::exit(1);
    }
    let _ = ArticleQuery::default();
}
