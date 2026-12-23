//! Wave 15 live news scenario (local only, v0.1).
//!
//! Real network, production path: probes every bundled source
//! (BBC Persian/Pashto/World/Asia, Al Jazeera, Khaama Press,
//! Ariana News) through `bundled::probe_bundled_health` into one
//! store, re-probes to prove dedupe, then reports cluster state
//! (including cross-language clusters formed from live fa/ps/en
//! coverage) and the SSRF guard's refusal stance. Persian/Pashto
//! text is external data only; every label printed here is English.
//!
//! Run: cargo run -j1 -p unified-news --example wave15_live
//! Exit code 0 only if the core assertions hold (at least the two
//! BBC fa/ps feeds healthy, dedupe clean, SSRF refusals exact).
//! Prints one JSON object.

use std::collections::HashMap;
use unified_news::bundled::probe_bundled_health;
use unified_news::fetch::{check_url, FetchOptions};
use unified_news::pipeline::FeedState;
use unified_news::store::NewsDb;

fn main() {
    let opts = FetchOptions::default();
    let now_ms = unified_core::now_ms();
    let mut db = NewsDb::new();
    let mut states: Vec<FeedState> = Vec::new();
    let mut checks: Vec<(String, bool, String)> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        checks.push((name.to_string(), ok, detail));
    };

    // 1) Live probe of the whole bundled pack into one store.
    let first = probe_bundled_health(&mut db, &mut states, &opts, now_ms);
    let healthy = first.iter().filter(|r| r.ok && r.status == 200 && r.items_seen > 0).count();
    let fa = first.iter().find(|r| r.language == "fa");
    let ps = first.iter().find(|r| r.language == "ps");
    check("bundled_fa_healthy",
        fa.map(|r| r.ok && r.items_seen > 0).unwrap_or(false),
        format!("{:?}", fa.map(|r| (r.status, r.items_seen, r.health.clone()))));
    check("bundled_ps_healthy",
        ps.map(|r| r.ok && r.items_seen > 0).unwrap_or(false),
        format!("{:?}", ps.map(|r| (r.status, r.items_seen, r.health.clone()))));
    check("bundled_majority_healthy", healthy >= 5,
        format!("healthy={healthy}/{}", first.len()));
    let after_first = db.len();
    let clustered_first: usize = first.iter().map(|r| r.clustered).sum();
    let cross_first: usize = first.iter().map(|r| r.clustered_cross_language).sum();

    // 2) Re-probe: dedupe must insert (almost) nothing new. A story
    //    published between probes is the only legitimate exception.
    let second = probe_bundled_health(&mut db, &mut states, &opts, now_ms + 60_000);
    let inserted_second: usize = second.iter().map(|r| r.inserted).sum();
    let seen_second: usize = second.iter().map(|r| r.items_seen).sum();
    check("reprobe_dedupes", inserted_second <= 3 && seen_second > 0,
        format!("seen={seen_second} inserted={inserted_second} store {after_first} -> {}",
            db.len()));

    // 3) Cluster census over the live store.
    let stats = db.stats();
    let page_items = &db.articles;
    let mut sizes: HashMap<&str, usize> = HashMap::new();
    let mut langs: HashMap<&str, Vec<&str>> = HashMap::new();
    for a in page_items {
        *sizes.entry(a.cluster_id.as_str()).or_default() += 1;
        let entry = langs.entry(a.cluster_id.as_str()).or_default();
        if !entry.contains(&a.language.as_str()) {
            entry.push(a.language.as_str());
        }
    }
    let multi = sizes.values().filter(|&&n| n > 1).count();
    let largest = sizes.values().copied().max().unwrap_or(0);
    let multi_language_clusters = langs.values().filter(|l| l.len() > 1).count();
    // Sample multi-article clusters (titles are data only).
    let mut samples: Vec<serde_json::Value> = Vec::new();
    for (cluster_id, &size) in sizes.iter().filter(|(_, &n)| n > 1).take(6) {
        let titles: Vec<&str> = page_items.iter()
            .filter(|a| &a.cluster_id == cluster_id)
            .map(|a| a.title.as_str())
            .collect();
        samples.push(serde_json::json!({
            "size": size,
            "languages": langs.get(cluster_id).cloned().unwrap_or_default(),
            "titles_data_only": titles,
        }));
    }
    check("store_consistent", stats.total == db.len() && stats.total >= after_first,
        format!("total={} clusters={} sources={} by_language={:?}",
            stats.total, stats.clusters, stats.sources, stats.by_language));

    // 4) SSRF stance, unchanged and narrow (flagged for Ali's veto;
    //    wave 15 does not widen it): private/metadata/localhost and
    //    fake-IP *literals* are refused at URL check; only a DNS
    //    name whose every answer is in the fake-IP proxy pool is
    //    allowed through resolution, with port + TLS checks intact.
    let refused = [
        "https://127.0.0.1/feed",
        "https://10.0.0.5/feed",
        "https://192.168.1.1/feed",
        "https://169.254.169.254/latest/meta-data",
        "https://[::1]/feed",
        "https://localhost/feed",
        "https://metadata.google.internal/feed",
        "https://198.18.0.7/feed",
        "https://feeds.bbci.co.uk:22/persian/rss.xml",
        "https://user:pass@feeds.bbci.co.uk/persian/rss.xml",
    ];
    let refused_ok = refused.iter().all(|u| check_url(u, false).is_err());
    check("ssrf_refusals_exact", refused_ok,
        format!("refused {}/{}", refused.iter().filter(|u| check_url(u, false).is_err()).count(),
            refused.len()));
    check("ssrf_bundled_urls_allowed",
        first.iter().all(|r| check_url(&r.feed_url, false).is_ok()),
        "all bundled feed URLs pass the URL guard".into());

    let all_ok = checks.iter().all(|(_, ok, _)| *ok);
    let out = serde_json::json!({
        "scenario": "wave15 news live (bundled pack health + clustering + dedupe + SSRF stance)",
        "bundled_first_probe": first,
        "bundled_second_probe": second,
        "bundled_second_probe_inserted": inserted_second,
        "bundled_second_probe_seen": seen_second,
        "clustered_on_first_probe": clustered_first,
        "clustered_cross_language_on_first_probe": cross_first,
        "store": {"total": stats.total, "clusters": stats.clusters,
                  "sources": stats.sources, "by_language": stats.by_language,
                  "multi_article_clusters": multi,
                  "largest_cluster": largest,
                  "multi_language_clusters": multi_language_clusters},
        "cluster_samples_data_only": samples,
        "checks": checks.iter().map(|(n, ok, d)| serde_json::json!(
            {"name": n, "ok": ok, "detail": d})).collect::<Vec<_>>(),
        "all_ok": all_ok,
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    std::process::exit(if all_ok { 0 } else { 1 });
}
