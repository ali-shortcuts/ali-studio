//! Bundled default news sources (wave 15) and their health probe.
//!
//! The crate previously shipped no default feed list: the OPML pack
//! was entirely operator-supplied, so a fresh install showed an
//! empty news section. [`bundled_pack`] is the small vetted starter
//! pack. Every URL in it was live-verified through this crate's own
//! SSRF-guarded fetcher on 2026-12-22 (HTTP 200, parseable RSS,
//! fresh items with summaries): BBC Persian, BBC Pashto, BBC World,
//! BBC Asia, Al Jazeera (English), Khaama Press and Ariana News
//! (Afghanistan-focused English). Two further candidates probed the
//! same day failed and were deliberately NOT bundled: Pajhwok
//! (`https://pajhwok.com/feed/`, write error) and TOLOnews
//! (`https://tolonews.com/rss.xml`, TLS connection closed without
//! close_notify). They can be added by the operator via OPML once
//! they answer cleanly; bundling a dead feed would poison the
//! health surface with a permanent failure.
//!
//! Titles/labels here are English; fa/ps article content arriving
//! from these feeds stays external data. The health probe reuses
//! the production pipeline ([`crate::pipeline::ingest_pack_tracked`]
//! shape via per-feed [`FeedState`]) so "bundled sources health" is
//! the same verdict the poller would record, never a side channel.

use crate::fetch::{CircuitBreaker, DomainRateLimiter, FetchOptions, RetryPolicy};
use crate::opml::{FeedPack, FeedSource};
use crate::pipeline::{ingest_url_tracked, FeedState, PollTier};
use crate::store::NewsDb;
use serde::{Deserialize, Serialize};

fn source(
    title: &str,
    xml_url: &str,
    html_url: &str,
    folder: &str,
    language: &str,
    scope: &str,
    priority: &str,
) -> FeedSource {
    FeedSource {
        title: title.into(),
        xml_url: xml_url.into(),
        html_url: Some(html_url.into()),
        folder: vec![folder.into()],
        category_key: None,
        language: Some(language.into()),
        scope: Some(scope.into()),
        priority: Some(priority.into()),
        source_type: Some("bundled-verified".into()),
    }
}

/// The bundled starter pack (see module docs for provenance).
/// Operators can import it into their own pack, edit it, or replace
/// it entirely; nothing here is fetched until the poller runs.
pub fn bundled_pack() -> FeedPack {
    FeedPack {
        title: "Bundled sources (v0.1)".into(),
        feeds: vec![
            source(
                "BBC Persian",
                "https://feeds.bbci.co.uk/persian/rss.xml",
                "https://www.bbc.com/persian",
                "Afghanistan and region",
                "fa",
                "regional",
                "3",
            ),
            source(
                "BBC Pashto",
                "https://feeds.bbci.co.uk/pashto/rss.xml",
                "https://www.bbc.com/pashto",
                "Afghanistan and region",
                "ps",
                "regional",
                "3",
            ),
            source(
                "Khaama Press",
                "https://www.khaama.com/feed/",
                "https://www.khaama.com",
                "Afghanistan and region",
                "en",
                "afghanistan",
                "3",
            ),
            source(
                "Ariana News",
                "https://www.ariananews.af/feed/",
                "https://www.ariananews.af",
                "Afghanistan and region",
                "en",
                "afghanistan",
                "3",
            ),
            source(
                "BBC Asia",
                "https://feeds.bbci.co.uk/news/world/asia/rss.xml",
                "https://www.bbc.com/news/world/asia",
                "World",
                "en",
                "global",
                "2",
            ),
            source(
                "BBC World",
                "https://feeds.bbci.co.uk/news/world/rss.xml",
                "https://www.bbc.com/news/world",
                "World",
                "en",
                "global",
                "2",
            ),
            source(
                "Al Jazeera",
                "https://www.aljazeera.com/xml/rss/all.xml",
                "https://www.aljazeera.com",
                "World",
                "en",
                "global",
                "2",
            ),
        ],
    }
}

/// One bundled source's health after a live probe run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BundledHealth {
    pub title: String,
    pub feed_url: String,
    pub language: String,
    /// HTTP status of the probe fetch (0 = transport/SSRF failure).
    pub status: u16,
    pub ok: bool,
    /// Items the feed carried in this run.
    pub items_seen: usize,
    /// Items newly inserted into the store in this run.
    pub inserted: usize,
    /// Inserted items that joined an existing story cluster.
    pub clustered: usize,
    /// Of those, joined via the cross-language anchor bridge.
    pub clustered_cross_language: usize,
    /// FeedState health verdict after this run (HEALTHY, EMPTY, ...).
    pub health: String,
    pub health_score: u8,
    /// Error text when the probe failed (host-level, no secrets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Probe every bundled source once, ingesting into `db` through the
/// tracked pipeline (so health/backoff state is the production
/// verdict) and returning one health row per source, in pack order.
/// Sequential and bounded by the pack size; failures are recorded
/// per source and never abort the probe.
pub fn probe_bundled_health(
    db: &mut NewsDb,
    states: &mut Vec<FeedState>,
    opts: &FetchOptions,
    now_ms: u128,
) -> Vec<BundledHealth> {
    let pack = bundled_pack();
    let retry = RetryPolicy::default();
    let mut breaker = CircuitBreaker::new(3, 5 * 60 * 1000);
    let mut limiter = DomainRateLimiter::new(30);
    let mut rows = Vec::with_capacity(pack.feeds.len());
    for feed in &pack.feeds {
        let meta = crate::store::FeedMeta {
            source_name: feed.title.clone(),
            category_key: feed.category_key.clone(),
            language: feed.language.clone(),
            scope: feed.scope.clone(),
            feed_url: feed.xml_url.clone(),
            priority: feed
                .priority
                .as_deref()
                .and_then(|p| p.parse::<u8>().ok())
                .unwrap_or(3),
            official_realtime: false,
        };
        let state = match states.iter_mut().find(|s| s.feed_url == feed.xml_url) {
            Some(existing) => existing,
            None => {
                states.push(FeedState::new(&feed.xml_url));
                states.last_mut().expect("just pushed")
            }
        };
        let result = ingest_url_tracked(
            db,
            &feed.xml_url,
            &meta,
            opts,
            state,
            PollTier::Normal,
            &retry,
            &mut breaker,
            &mut limiter,
            now_ms,
        );
        let (health, health_score) = state.effective_health(PollTier::Normal, now_ms);
        rows.push(BundledHealth {
            title: feed.title.clone(),
            feed_url: feed.xml_url.clone(),
            language: feed.language.clone().unwrap_or_default(),
            status: result.status,
            ok: result.ok,
            items_seen: result.report.seen,
            inserted: result.report.inserted,
            clustered: result.report.clustered,
            clustered_cross_language: result.report.clustered_cross_language,
            health,
            health_score,
            error: result.error,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_pack_shape_and_ssrf_clean() {
        let pack = bundled_pack();
        assert_eq!(pack.feeds.len(), 7);
        // Every bundled URL passes the SSRF guard's URL check and is
        // https on a public host name (never an IP literal).
        for feed in &pack.feeds {
            assert!(feed.xml_url.starts_with("https://"), "{}", feed.xml_url);
            crate::fetch::check_url(&feed.xml_url, false)
                .unwrap_or_else(|e| panic!("bundled {} refused: {e}", feed.xml_url));
            assert_eq!(feed.source_type.as_deref(), Some("bundled-verified"));
            assert!(!feed.title.is_empty());
        }
        // Languages covered: fa, ps and en.
        let langs: std::collections::HashSet<&str> =
            pack.feeds.iter().filter_map(|f| f.language.as_deref()).collect();
        assert!(langs.contains("fa") && langs.contains("ps") && langs.contains("en"));
        // No duplicate canonical feed URLs.
        let mut deduped = pack.clone();
        assert_eq!(deduped.dedup(), 0);
        // OPML round-trip preserves the pack exactly, so the bundled
        // pack can be exported/imported like any operator pack.
        assert_eq!(crate::opml::parse_opml(&pack.to_opml()), pack);
        // The two candidates that failed live probing are absent.
        assert!(!pack.feeds.iter().any(|f| f.xml_url.contains("pajhwok")));
        assert!(!pack.feeds.iter().any(|f| f.xml_url.contains("tolonews")));
    }
}
