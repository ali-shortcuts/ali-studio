//! Wave 16 live news scenario (local only, v0.1).
//!
//! Bounded real-network proof through the production path:
//! three bundled feeds (BBC Persian fa, BBC Pashto ps, Khaama
//! Press en) ingested once into one store, the fa feed re-ingested
//! to prove dedupe, feed autodiscovery against the BBC Persian
//! homepage, search operators over the live store, cluster census,
//! and the wave-16 SSRF refusal stance. Persian/Pashto text is
//! external data only; every label printed here is English.
//!
//! Run: cargo run -j2 -p unified-news --example wave16_live
//! Exit code 0 only if the core assertions hold (fa+ps healthy,
//! dedupe clean, SSRF refusals exact). Prints one JSON object.

use std::collections::HashMap;
use unified_news::bundled::bundled_pack;
use unified_news::fetch::{check_url, fetch_url, FetchOptions};
use unified_news::pipeline::ingest_url;
use unified_news::store::{ArticleQuery, FeedMeta, NewsDb};
use unified_news::{discover_feed_links, normalize::parse_search_query};

fn main() {
    let opts = FetchOptions {
        timeout: std::time::Duration::from_secs(15),
        ..Default::default()
    };
    let pack = bundled_pack();
    let chosen: Vec<_> = pack
        .feeds
        .iter()
        .filter(|f| {
            matches!(f.language.as_deref(), Some("fa") | Some("ps"))
                || f.title == "Khaama Press"
        })
        .collect();
    let mut db = NewsDb::new();
    let mut checks: Vec<(String, bool, String)> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        checks.push((name.to_string(), ok, detail));
    };

    // 1) Live ingest of the three chosen bundled feeds.
    let mut rows = Vec::new();
    for feed in &chosen {
        let meta = FeedMeta {
            source_name: feed.title.clone(),
            language: feed.language.clone(),
            scope: feed.scope.clone(),
            feed_url: feed.xml_url.clone(),
            priority: 3,
            ..Default::default()
        };
        let result = ingest_url(&mut db, &feed.xml_url, &meta, &opts);
        rows.push(serde_json::json!({
            "title": feed.title,
            "language": feed.language,
            "ok": result.ok,
            "status": result.status,
            "seen": result.report.seen,
            "inserted": result.report.inserted,
            "clustered": result.report.clustered,
            "clustered_cross_language": result.report.clustered_cross_language,
            "warning": result.warning,
            "error": result.error,
        }));
    }
    let fa_ok = rows.iter().any(|r| {
        r["language"] == "fa" && r["ok"] == true && r["seen"].as_u64().unwrap_or(0) > 0
    });
    let ps_ok = rows.iter().any(|r| {
        r["language"] == "ps" && r["ok"] == true && r["seen"].as_u64().unwrap_or(0) > 0
    });
    check("live_fa_feed", fa_ok, format!("rows={rows:?}"));
    check("live_ps_feed", ps_ok, String::new());
    let after_first = db.len();

    // 2) Re-ingest the fa feed: dedupe must insert (almost) nothing.
    let mut dedupe_inserted = usize::MAX;
    if let Some(feed) = chosen.iter().find(|f| f.language.as_deref() == Some("fa")) {
        let meta = FeedMeta {
            source_name: feed.title.clone(),
            language: feed.language.clone(),
            feed_url: feed.xml_url.clone(),
            priority: 3,
            ..Default::default()
        };
        let again = ingest_url(&mut db, &feed.xml_url, &meta, &opts);
        dedupe_inserted = again.report.inserted;
        check(
            "reingest_dedupes",
            again.ok && again.report.inserted <= 2,
            format!(
                "seen={} inserted={} store {after_first} -> {}",
                again.report.seen,
                again.report.inserted,
                db.len()
            ),
        );
    }

    // 3) Autodiscovery against a live homepage (reported, not a
    //    hard assertion: a publisher may not advertise a feed).
    let mut discovery = serde_json::json!({"attempted": false});
    if let Some(feed) = chosen.iter().find(|f| f.language.as_deref() == Some("fa")) {
        if let Some(home) = &feed.html_url {
            let html_opts = FetchOptions {
                allow_html: true,
                max_bytes: 4 << 20,
                timeout: std::time::Duration::from_secs(15),
                ..Default::default()
            };
            discovery = match fetch_url(home, &html_opts) {
                Ok(resp) => {
                    let found = discover_feed_links(&resp.body, &resp.final_url);
                    serde_json::json!({
                        "attempted": true,
                        "homepage": home,
                        "status": resp.status,
                        "discovered": found.iter().map(|f| serde_json::json!({
                            "url": f.url,
                            "title": f.title,
                            "content_type": f.content_type,
                        })).collect::<Vec<_>>(),
                    })
                }
                Err(e) => serde_json::json!({
                    "attempted": true, "homepage": home, "error": e,
                }),
            };
        }
    }

    // 4) Search operators over the live store.
    let count = |q: &str| {
        db.query(&ArticleQuery {
            search: Some(q.to_string()),
            limit: 100,
            ..Default::default()
        })
        .map(|p| p.items.len())
        .unwrap_or(0)
    };
    let search = serde_json::json!({
        "lang_fa": count("lang:fa"),
        "lang_ps": count("lang:ps"),
        "has_image": count("has:image"),
        "source_bbc": count("source:bbc"),
        "operator_parse": format!("{:?}", parse_search_query("flood lang:fa has:image")),
    });
    check(
        "search_operators_live",
        search["lang_fa"].as_u64().unwrap_or(0) > 0
            && search["lang_ps"].as_u64().unwrap_or(0) > 0,
        format!("{search}"),
    );

    // 5) Cluster census over the live store.
    let stats = db.stats();
    let mut sizes: HashMap<&str, usize> = HashMap::new();
    let mut langs: HashMap<&str, Vec<&str>> = HashMap::new();
    for a in &db.articles {
        *sizes.entry(a.cluster_id.as_str()).or_default() += 1;
        let entry = langs.entry(a.cluster_id.as_str()).or_default();
        if !entry.contains(&a.language.as_str()) {
            entry.push(a.language.as_str());
        }
    }
    let multi = sizes.values().filter(|&&n| n > 1).count();
    let multi_language = langs.values().filter(|l| l.len() > 1).count();

    // 6) Wave-16 SSRF stance: special-purpose ranges, embedded
    //    forms and hostname shapes refused; bundled URLs allowed.
    let refused = [
        "https://127.0.0.1/feed",
        "https://169.254.169.254/latest/meta-data",
        "https://192.31.196.1/feed",
        "https://[::7f00:1]/feed",
        "https://[64:ff9b:1::7f00:1]/feed",
        "https://[3fff::1]/feed",
        "https://[2001:20::1]/feed",
        "https://intranet/feed",
        "https://feeds.example.onion/feed",
        "https://x.test/feed",
        "https://_dmarc.example.com/feed",
        "https://example.123/feed",
        "https://feeds.bbci.co.uk:22/persian/rss.xml",
        "https://user:pass@feeds.bbci.co.uk/persian/rss.xml",
    ];
    let refused_ok = refused.iter().all(|u| check_url(u, false).is_err());
    check(
        "ssrf_refusals_exact",
        refused_ok,
        format!(
            "refused {}/{}",
            refused.iter().filter(|u| check_url(u, false).is_err()).count(),
            refused.len()
        ),
    );
    check(
        "ssrf_bundled_urls_allowed",
        pack.feeds.iter().all(|f| check_url(&f.xml_url, false).is_ok()),
        "all bundled feed URLs pass the URL guard".into(),
    );

    let all_ok = checks.iter().all(|(_, ok, _)| *ok);
    let out = serde_json::json!({
        "scenario": "wave16 news live (fa/ps/en ingest + dedupe + autodiscovery + search operators + SSRF)",
        "feeds": rows,
        "dedupe_reingest_inserted": dedupe_inserted,
        "autodiscovery": discovery,
        "search": search,
        "store": {
            "total": stats.total,
            "clusters": stats.clusters,
            "sources": stats.sources,
            "by_language": stats.by_language,
            "multi_article_clusters": multi,
            "multi_language_clusters": multi_language,
        },
        "checks": checks.iter().map(|(n, ok, d)| serde_json::json!(
            {"name": n, "ok": ok, "detail": d})).collect::<Vec<_>>(),
        "all_ok": all_ok,
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    std::process::exit(if all_ok { 0 } else { 1 });
}
