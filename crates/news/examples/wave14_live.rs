//! Wave 14 live news scenario (local only, v0.1).
//!
//! Real binary, real network: ingests two live public feeds (BBC
//! Persian + BBC Pashto) through the production pipeline
//! (`pipeline::ingest_url` -> fetch -> parse -> store), re-ingests
//! the first feed to prove dedupe, then proves search and reports
//! cluster state. Persian/Pashto text is external data only; every
//! label printed here is English. A clearly labelled fixture pair
//! (same story, rewritten headline, two sources) proves the
//! clustering mechanism deterministically in case the live feeds
//! happen to share no story at run time.
//!
//! Run: cargo run -j1 -p unified-news --example wave14_live
//! Exit code 0 only if every assertion holds. Prints one JSON object.

use std::collections::HashMap;
use unified_news::fetch::FetchOptions;
use unified_news::pipeline::{ingest_url, ingest_xml};
use unified_news::store::{ArticleQuery, FeedMeta, NewsDb, QuerySort};

const FA_FEED: &str = "https://feeds.bbci.co.uk/persian/rss.xml";
const PS_FEED: &str = "https://feeds.bbci.co.uk/pashto/rss.xml";

fn meta(source: &str, lang: &str, url: &str) -> FeedMeta {
    FeedMeta {
        source_name: source.into(),
        category_key: None,
        language: Some(lang.into()),
        scope: None,
        feed_url: url.into(),
        priority: 3,
        official_realtime: false,
    }
}

fn main() {
    let opts = FetchOptions::default();
    let mut db = NewsDb::new();
    let mut checks: Vec<(String, bool, String)> = Vec::new();
    let mut check = |name: &str, ok: bool, detail: String| {
        checks.push((name.to_string(), ok, detail));
    };

    // 1) Live ingest, Persian feed.
    let fa = ingest_url(&mut db, FA_FEED, &meta("BBC Persian (live)", "fa", FA_FEED), &opts);
    check("live_fa_fetch_ok", fa.ok && fa.status == 200,
        format!("ok={} status={} error={:?}", fa.ok, fa.status, fa.error));
    check("live_fa_inserted", fa.report.inserted > 0,
        format!("seen={} inserted={} rejected={}", fa.report.seen, fa.report.inserted, fa.report.rejected));
    let after_fa = db.len();

    // 2) Re-ingest the same live feed: dedupe must insert nothing new
    //    (a story published between the two fetches is the only
    //    legitimate exception, so allow at most 2 fresh inserts and
    //    require the rest to be counted as duplicates).
    let fa2 = ingest_url(&mut db, FA_FEED, &meta("BBC Persian (live)", "fa", FA_FEED), &opts);
    let dupes = fa2.report.duplicates_url + fa2.report.duplicates_title
        + fa2.report.duplicates_guid;
    check("live_fa_reingest_dedupes",
        fa2.ok && fa2.report.inserted <= 2 && dupes + fa2.report.inserted >= fa2.report.seen.saturating_sub(2),
        format!("seen={} inserted={} duplicates={} (url={} title={} guid={})",
            fa2.report.seen, fa2.report.inserted, dupes,
            fa2.report.duplicates_url, fa2.report.duplicates_title, fa2.report.duplicates_guid));

    // 3) Live ingest, Pashto feed (second source/language).
    let ps = ingest_url(&mut db, PS_FEED, &meta("BBC Pashto (live)", "ps", PS_FEED), &opts);
    check("live_ps_fetch_ok", ps.ok && ps.status == 200,
        format!("ok={} status={} error={:?}", ps.ok, ps.status, ps.error));
    check("live_ps_inserted", ps.report.inserted > 0,
        format!("seen={} inserted={} clustered={} clustered_cross_language={}",
            ps.report.seen, ps.report.inserted, ps.report.clustered,
            ps.report.clustered_cross_language));

    // 4) Search: derive a real token from an ingested Persian title
    //    (data-driven, no hard-coded headline) and require hits.
    let page = db.query(&ArticleQuery { limit: 100, ..Default::default() })
        .expect("query page");
    let token = page.items.iter()
        .flat_map(|a| a.title.split_whitespace())
        .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|t| t.chars().count() >= 4)
        .max_by_key(|t| t.chars().count())
        .unwrap_or("")
        .to_string();
    let hits = db.query(&ArticleQuery {
        search: Some(token.clone()), sort: QuerySort::Relevance, limit: 100,
        ..Default::default()
    }).expect("search query");
    check("search_live_token_hits", !token.is_empty() && !hits.items.is_empty(),
        format!("token={token:?} hits={}", hits.items.len()));
    // English alias search over the same store (province/city aliases
    // are indexed); reported, not asserted: today's headlines may
    // legitimately not mention Kabul.
    let kabul = db.query(&ArticleQuery {
        search: Some("kabul".into()), sort: QuerySort::Relevance, limit: 100,
        ..Default::default()
    }).expect("kabul query");
    // Nonsense search must return zero (no false positives).
    let none = db.query(&ArticleQuery {
        search: Some("zzqxw-nonexistent-term".into()), limit: 100,
        ..Default::default()
    }).expect("empty search");
    check("search_no_false_positives", none.items.is_empty(),
        format!("hits={}", none.items.len()));

    // 5) Cluster state over the live store.
    let stats = db.stats();
    let mut sizes: HashMap<&str, usize> = HashMap::new();
    for a in &page.items { *sizes.entry(a.cluster_id.as_str()).or_default() += 1; }
    let multi = sizes.values().filter(|&&n| n > 1).count();
    let largest = sizes.values().copied().max().unwrap_or(0);
    check("store_consistent", stats.total == db.len() && stats.total >= after_fa,
        format!("total={} clusters={} sources={} by_language={:?}",
            stats.total, stats.clusters, stats.sources, stats.by_language));

    // 6) Labelled fixture: same story from two sources, rewritten
    //    headline. Deterministic clustering proof through the same
    //    ingest path (ingest_xml), independent of live headlines.
    let flood = "Floods swept through Herat province on Monday killing at least \
        twelve people and destroying hundreds of homes, officials said. Rescue \
        teams were dispatched to the worst hit districts where roads were cut \
        off and drinking water ran short. The weather department warned that \
        heavy rain would continue for two more days across western districts.";
    let flood_rewrite = "Rescue teams were dispatched to the worst hit districts \
        of Herat where roads were cut off and drinking water ran short after \
        floods swept through the province on Monday. Officials said at least \
        twelve people were killed and hundreds of homes destroyed, and the \
        weather department warned heavy rain would continue for two more days.";
    let quake = "An earthquake struck Badakhshan province before dawn on Tuesday, \
        damaging mud brick houses in remote mountain villages and injuring \
        several residents, local officials reported. Aid agencies sent tents \
        and blankets while engineers inspected bridges and the main highway \
        for cracks caused by the tremor and falling rocks along the valley.";
    let feed = |title: &str, body: &str, link: &str| format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><rss version=\"2.0\"><channel>\
         <title>fixture</title><item><title>{title}</title><link>{link}</link>\
         <description>{body}</description></item></channel></rss>");
    let mut fdb = NewsDb::new();
    let r1 = ingest_xml(&mut fdb, &feed("Herat floods kill twelve", flood,
        "https://fixture-a.example/herat-floods"),
        &meta("Fixture A", "en", "https://fixture-a.example/rss"));
    let r2 = ingest_xml(&mut fdb, &feed("Twelve dead as Herat floods spread", flood_rewrite,
        "https://fixture-b.example/herat-floods-rewrite"),
        &meta("Fixture B", "en", "https://fixture-b.example/rss"));
    let r3 = ingest_xml(&mut fdb, &feed("Badakhshan earthquake damages villages", quake,
        "https://fixture-b.example/badakhshan-quake"),
        &meta("Fixture B", "en", "https://fixture-b.example/rss"));
    let fstats = fdb.stats();
    check("fixture_same_story_clusters",
        r1.inserted == 1 && r2.inserted == 1 && r2.clustered == 1,
        format!("r1={r1:?} r2.clustered={} clustered_body={}", r2.clustered, r2.clustered_body));
    check("fixture_unrelated_stays_separate",
        r3.inserted == 1 && r3.clustered == 0 && fstats.total == 3 && fstats.clusters == 2,
        format!("r3.clustered={} total={} clusters={}", r3.clustered, fstats.total, fstats.clusters));
    // Fixture dedupe: exact re-ingest inserts nothing.
    let r4 = ingest_xml(&mut fdb, &feed("Herat floods kill twelve", flood,
        "https://fixture-a.example/herat-floods"),
        &meta("Fixture A", "en", "https://fixture-a.example/rss"));
    check("fixture_reingest_dedupes", r4.inserted == 0 && fdb.len() == 3,
        format!("r4={r4:?} len={}", fdb.len()));

    let sample_titles: Vec<&str> = page.items.iter().take(5).map(|a| a.title.as_str()).collect();
    let all_ok = checks.iter().all(|(_, ok, _)| *ok);
    let out = serde_json::json!({
        "scenario": "wave14 news live (BBC Persian + BBC Pashto) + labelled fixture cluster",
        "live_feeds": [FA_FEED, PS_FEED],
        "fa_first": {"status": fa.status, "report": fa.report},
        "fa_reingest": {"status": fa2.status, "report": fa2.report},
        "ps_first": {"status": ps.status, "report": ps.report},
        "store": {"total": stats.total, "clusters": stats.clusters,
                  "sources": stats.sources, "by_language": stats.by_language,
                  "by_category": stats.by_category,
                  "multi_article_clusters_in_first_page": multi,
                  "largest_cluster_in_first_page": largest},
        "search": {"derived_token": token, "hits": hits.items.len(),
                   "kabul_alias_hits": kabul.items.len()},
        "sample_titles_data_only": sample_titles,
        "checks": checks.iter().map(|(n, ok, d)| serde_json::json!(
            {"name": n, "ok": ok, "detail": d})).collect::<Vec<_>>(),
        "all_ok": all_ok,
    });
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    std::process::exit(if all_ok { 0 } else { 1 });
}
